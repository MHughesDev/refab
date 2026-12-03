"""The CAD worker's task functions: ``cad.build`` and ``cad.inspect``.

``worker-protocol.md``, "Tasks". ``cad.build``'s stages are ``check``,
``build``, ``split`` (only with a split), ``export`` and ``render``. The
document is checked (stages 1 to 3 of ``design-document.md``, "Checking and
refusal") before the CAD kernel's modelling code is imported: a refused
document ends with ``design_invalid`` and never loads it.

``cad.inspect`` (a design that starts from an uploaded STEP model): stages
``read``, ``export`` and ``render``; outputs ``clean`` (STL), ``preview``
(GLB) and ``render_<view>``.
"""

from __future__ import annotations

import logging
from pathlib import Path
from typing import Any

from ..protocol import models
from ..protocol.design import DesignDocumentInvalid
from ..runtime import Output, RunContext, TaskError, TaskResult
from .check import Checked, check
from .errors import Code, KernelError

log = logging.getLogger("refab_workers.cad")

E = models.WorkerErrorCode

RENDER_LINEAR_MM = 0.1
RENDER_ANGULAR_RAD = 0.3
UNITS_SMALL_MM = 2.0
UNITS_LARGE_MM = 1000.0
STEP_TIMESTAMP = "2000-01-01T00:00:00"

# Kernel errors that have their own worker code; the others (split_impossible,
# split_no_target) are sent as geometry_failed with the code in detail.errors.
KERNEL_CODES = {
    Code.geometry_failed: E.geometry_failed,
    Code.selection_empty: E.selection_empty,
    Code.selection_too_large: E.selection_too_large,
    Code.reference_invalid: E.reference_invalid,
    Code.result_not_solid: E.result_not_solid,
    Code.result_too_large: E.result_too_large,
}

MEDIA = {".stl": "model/stl", ".3mf": "model/3mf", ".step": "model/step", ".glb": "model/gltf-binary"}


class _Stages:
    def __init__(self, ctx: RunContext, names: tuple[str, ...]) -> None:
        self.ctx = ctx
        self.names = names

    def start(self, name: str, message: str, within: float = 0.0) -> None:
        self.ctx.check_cancelled()
        i = self.names.index(name)
        n = len(self.names)
        self.ctx.progress(name, i + 1, n, (i + within) / n, message)


def _detail(errors: list[models.DesignError]) -> dict[str, Any]:
    return {"errors": [e.model_dump(mode="json", exclude_none=True) for e in errors]}


def _kernel_error(e: KernelError) -> TaskError:
    code = KERNEL_CODES.get(e.error.code, E.geometry_failed)
    return TaskError(code, "The CAD kernel could not build the design.", detail=_detail([e.error]))


def _size(values: tuple[float, float, float]) -> models.WorkerSize:
    x, y, z = (round(float(s), 4) for s in values)
    return models.WorkerSize(x=x, y=y, z=z)


def _volume(target: models.WorkerTarget | None) -> tuple[float, float, float] | None:
    if target is None:
        return None
    bv = target.build_volume_mm
    return (bv.x, bv.y, bv.z)


def _key_dimensions(checked: Checked, size: tuple[float, float, float]) -> list[models.WorkerKeyDimension]:
    out = []
    for name, p in checked.document.get("parameters", {}).items():
        if p.get("key"):
            out.append(models.WorkerKeyDimension(name=models.DesignName(name), value=float(p["value"]),
                                                 unit=models.DesignUnit(p["unit"])))
    for axis, value in zip("xyz", size):
        out.append(models.WorkerKeyDimension(name=models.DesignName(f"size_{axis}"), value=round(float(value), 4),
                                             unit=models.DesignUnit.mm))
    return out


def _is_mesh_only(doc: dict[str, Any]) -> bool:
    """A document whose only feature is one `import` of a mesh in `add` mode."""
    features = doc["features"]
    if len(features) != 1 or features[0]["type"] != "import" or features[0].get("mode", "add") != "add":
        return False
    refs = {r["id"]: r for r in doc.get("references", [])}
    return refs[features[0]["reference"]]["kind"] == "mesh"


def _single_input(ctx: RunContext, name: str) -> Path:
    """A one-file input the task needs; a run without it is malformed."""
    if name not in ctx.run.inputs:
        raise TaskError(E.bad_request, f"The run has no {name} input.")
    value = ctx.input(name)
    if not isinstance(value, Path):
        raise TaskError(E.bad_request, f"The {name} input must be one file.")
    return value


def _references(ctx: RunContext) -> dict[str, Path]:
    if "references" not in ctx.run.inputs:
        return {}
    value = ctx.input("references")
    return value if isinstance(value, dict) else {}


# ------------------------------------------------------------ cad.build


def build(ctx: RunContext) -> TaskResult:
    params: models.WorkerBuildParams = ctx.params  # type: ignore[assignment]
    stages_check = _Stages(ctx, ("check", "build", "export", "render"))
    stages_check.start("check", "Checking the design")
    data = _single_input(ctx, "document").read_bytes()
    try:
        checked = check(data)
    except DesignDocumentInvalid as e:
        raise TaskError(E.design_invalid, "The design document failed its checks.", detail=_detail(e.errors)) from None
    doc = checked.document
    names = ("check", "build", "split", "export", "render") if "split" in doc else ("check", "build", "export", "render")
    stages = _Stages(ctx, names)
    mesh_only = _is_mesh_only(doc)
    warnings: list[tuple[str, str]] = []
    try:
        if mesh_only:
            stages.start("build", "Reading the scan")
            whole, render_mesh, solids, volume, part = _mesh_path(doc, _references(ctx))
        else:
            from . import kernel  # the CAD kernel loads only for a checked document

            stages.start("build", "Building the part")
            builder = kernel.Builder(checked, _references(ctx), ctx.check_cancelled)
            built = builder.build(lambda i, n: stages.start("build", f"Feature {i + 1} of {n}", i / n))
            part = built.part
            warnings += built.warnings
            whole = kernel.tessellate(part)
            render_mesh = kernel.tessellate(part, RENDER_LINEAR_MM, RENDER_ANGULAR_RAD)
            solids = built.solids
            volume = float(sum(s.volume for s in part.solids()))
        from . import export

        size = export.size(whole)
        target = params.target
        build_volume = _volume(target)
        pieces = None
        if "split" in doc:
            from . import split

            stages.start("split", "Cutting the part into pieces")
            pieces = split.split_part(whole, doc["split"], checked.params, target, ctx.check_cancelled)
            warnings += pieces.warnings
    except KernelError as e:
        raise _kernel_error(e) from None

    stages.start("export", "Writing the files")
    out = ctx.out_dir
    outputs: list[Output] = []
    for fmt in dict.fromkeys(params.exports):
        if fmt == models.WorkerExport.step:
            if mesh_only:
                continue
            from build123d import export_step

            export_step(part, out / "part.step", timestamp=STEP_TIMESTAMP)
            outputs.append(Output("step", "out/part.step", MEDIA[".step"]))
        elif fmt == models.WorkerExport.stl:
            export.write_stl(whole, out / "part.stl")
            outputs.append(Output("stl", "out/part.stl", MEDIA[".stl"]))
        elif fmt == models.WorkerExport.field_3mf:
            export.write_3mf([("part", whole)], out / "part.3mf")
            outputs.append(Output("3mf", "out/part.3mf", MEDIA[".3mf"]))
        elif fmt == models.WorkerExport.glb:
            export.write_glb(whole, out / "part.glb")
            outputs.append(Output("glb", "out/part.glb", MEDIA[".glb"]))
    piece_data: list[models.WorkerPiece] = []
    if pieces is not None:
        from . import split

        for i, piece in enumerate(pieces.pieces, start=1):
            ctx.check_cancelled()
            export.write_stl(piece.mesh, out / f"piece_{i}.stl")
            outputs.append(Output(f"piece_{i}", f"out/piece_{i}.stl", MEDIA[".stl"]))
            piece_data.append(models.WorkerPiece(index=i, kind=models.WorkerPieceKind(piece.kind),
                                                 bounding_box_mm=_size(piece.size), fits_target=piece.fits))
        laid = split.plate(pieces.pieces, build_volume[0] if build_volume else None)
        export.write_3mf([(f"piece_{i}", m) for i, m in enumerate(laid, start=1)], out / "plate.3mf")
        outputs.append(Output("plate", "out/plate.3mf", MEDIA[".3mf"]))

    stages.start("render", "Drawing the views")
    from ..render import renders

    for name, path in renders(render_mesh, params.renders, params.render_px, out, ctx.check_cancelled):
        outputs.append(Output(name, path, "image/png"))

    fits_target = None
    if build_volume is not None:
        from .split import fits

        fits_target = fits(size, build_volume)
    result = models.WorkerBuildData(
        bounding_box_mm=_size(size),
        volume_mm3=round(volume, 4),
        solids=solids,
        mesh_only=mesh_only,
        fits_target=fits_target,
        key_dimensions=_key_dimensions(checked, size),
        pieces=piece_data,
    )
    return TaskResult(
        data=result,
        outputs=outputs,
        warnings=[models.WorkerWarning(code=models.WorkerWarningCode(c), message=m) for c, m in warnings],
    )


def _mesh_path(doc: dict[str, Any], references: dict[str, Path]) -> tuple[Any, Any, int, float, None]:
    """A scan printed as it is: the mesh, without the CAD kernel."""
    from ..mesh import meshio, repair

    feature = doc["features"][0]
    path = references.get(feature["reference"])
    where = ["features", 0, "reference"]
    if path is None or not path.is_file():
        raise KernelError(Code.reference_invalid, where, "The referenced model was not given to the build.",
                          feature["id"])
    try:
        mesh = repair.orient_outward(repair.tidy(meshio.read(path)))
    except meshio.MeshReadError:
        mesh = None
    if mesh is None or len(mesh.faces) < 4 or not repair.is_watertight(mesh):
        raise KernelError(Code.reference_invalid, where, "The referenced mesh is not closed and watertight.",
                          feature["id"])
    from . import export

    if any(s > 1000.0 for s in export.size(mesh)):
        raise KernelError(Code.result_too_large, [], "The result is larger than 1000 mm along an axis.")
    pieces = repair.components(mesh.faces)
    count = int(pieces.max()) + 1 if len(pieces) else 0
    if not 1 <= count <= 16:
        raise KernelError(Code.result_not_solid, [], "The result is not 1 to 16 closed, valid solids.")
    return mesh, mesh, count, abs(repair.signed_volume(mesh)), None


# ------------------------------------------------------------ cad.inspect


def inspect(ctx: RunContext) -> TaskResult:
    params: models.WorkerRenderParams = ctx.params  # type: ignore[assignment]
    stages = _Stages(ctx, ("read", "export", "render"))
    stages.start("read", "Reading the model")
    path = _single_input(ctx, "model")
    from . import export, kernel

    try:
        from build123d import import_step

        shape = import_step(path)
        solids = shape.solids()
    except Exception:  # noqa: BLE001 - a file the kernel cannot read
        raise TaskError(E.input_invalid, "The model is not a STEP file this worker can read.") from None
    if not solids:
        raise TaskError(E.input_invalid, "The model holds no solid.")
    whole = kernel.tessellate(shape)
    drawn = kernel.tessellate(shape, RENDER_LINEAR_MM, RENDER_ANGULAR_RAD)

    stages.start("export", "Writing the files")
    out = ctx.out_dir
    export.write_stl(whole, out / "clean.stl")
    export.write_glb(whole, out / "preview.glb")
    outputs = [Output("clean", "out/clean.stl", MEDIA[".stl"]), Output("preview", "out/preview.glb", MEDIA[".glb"])]

    stages.start("render", "Drawing the views")
    from ..render import renders

    for name, rpath in renders(drawn, params.renders, params.render_px, out, ctx.check_cancelled):
        outputs.append(Output(name, rpath, "image/png"))
    size = export.size(whole)
    from ..mesh import repair

    data = models.WorkerInspectData(
        bounding_box_mm=_size(size),
        volume_mm3=round(float(sum(abs(s.volume) for s in solids)), 4),
        solids=len(solids),
        watertight=all(s.is_valid for s in solids) and repair.is_watertight(whole),
        units_suspect=all(s < UNITS_SMALL_MM for s in size) or all(s > UNITS_LARGE_MM for s in size),
    )
    return TaskResult(data=data, outputs=outputs)
