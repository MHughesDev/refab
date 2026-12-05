"""``photogrammetry.reconstruct`` (``worker-protocol.md``, "Tasks";
``photos-to-cad.md``, "Reconstruction").

Runs AliceVision's programs from the engine pack one stage at a time, each a
child process inside the run's job object, with its output in a log file
under ``tmp/av/logs`` (never on the worker's standard output, which carries
the protocol). The worker reads the programs' files between stages: the
markers each photo shows (``card_check``), the photos placed (``sfm``), the
markers placed and the scale (``scale``), and writes the outputs:
``out/mesh.ply``, ``out/cameras.json`` and ``out/markers.json``.

It never retries by itself: a GPU stage that fails ends with ``gpu_failed``
(``retry_on_cpu``) and the worker host starts the one CPU run.
"""

from __future__ import annotations

import json
import logging
import os
import shutil
import subprocess
import time
from collections import Counter
from pathlib import Path
from statistics import median
from typing import Any

import numpy as np

from ..protocol import models
from ..runtime import Output, RunContext, TaskError, TaskResult
from . import card, formats, pipeline
from .engine import MISSING_MESSAGE, EngineMissing, EnginePack, locate
from .pipeline import Commands, Work

log = logging.getLogger("refab_workers.photogrammetry")

E = models.WorkerErrorCode
P = models.WorkerPipeline

MIN_CARD_PHOTOS = 8
MIN_CARD_SHARE = 0.30
MIN_MARKERS_PER_PHOTO = 2
"""``card_check``: fewer than 8 photos, or under 30 % of them, showing 2 markers is ``scale_card_not_found``."""

MIN_REGISTERED = 15
MIN_REGISTERED_SHARE = 0.60
"""``sfm``: fewer than 15 photos, or under 60 % of them, placed is ``too_few_photos_registered``."""

POLL_S = 0.5
KILL_GRACE_S = 3.0


# ------------------------------------------------------------ choosing the pipeline


def choose_pipeline(requested: models.WorkerPipeline, tier: models.WorkerTier, pack: EnginePack) -> models.WorkerPipeline:
    """``full`` only when asked for, on a GPU tier the pack lists for ``full``; else ``draft``."""
    if requested == P.full and pack.runs_full_on(tier):
        return P.full
    return P.draft


# ------------------------------------------------------------ the run


class _Run:
    def __init__(self, ctx: RunContext) -> None:
        self.ctx = ctx
        self.params: models.WorkerReconstructParams = ctx.params  # type: ignore[assignment]
        self.work = Work(ctx.tmp_dir / "av")
        self.stage_seconds: dict[str, float] = {}
        self.stages: tuple[str, ...] = ()
        self.weights: dict[str, float] = {}
        self.pipeline = P.draft
        self.pack: EnginePack | None = None
        self.commands: Commands | None = None
        self._stage = ""
        self._started = 0.0

    # -------------------------------------------------------- progress

    def begin(self, stage: str, message: str) -> None:
        self.end()
        self.ctx.check_cancelled()
        self._stage = stage
        self._started = time.monotonic()
        self.report(0.0, message)

    def report(self, within: float, message: str) -> None:
        """Progress at ``within`` (0-1) of the current stage."""
        i = self.stages.index(self._stage)
        total = sum(self.weights.values())
        before = sum(self.weights[s] for s in self.stages[:i])
        fraction = (before + self.weights[self._stage] * min(1.0, max(0.0, within))) / total
        self.ctx.progress(self._stage, i + 1, len(self.stages), fraction, message)

    def end(self) -> None:
        if self._stage:
            self.stage_seconds[self._stage] = round(time.monotonic() - self._started, 3)
            self._stage = ""

    # -------------------------------------------------------- engine programs

    def run_program(self, stage: str, args: list[str], *, log_name: str | None = None) -> None:
        """Runs one program of the pack to its end; a failure ends the run."""
        assert self.pack is not None
        program = self.pack.program(pipeline.PROGRAMS[stage])
        log_path = self.work.logs / f"{log_name or stage}.log"
        env = _child_env(self.pack)
        log.info("stage %s: %s", stage, program.name)
        with open(log_path, "ab") as out:
            try:
                # Standard input is an empty pipe (never the protocol's; opening
                # the null device for writing is outside the audit hook's folders).
                proc = subprocess.Popen(
                    [str(program), *args], cwd=self.work.root, env=env,
                    stdin=subprocess.PIPE, stdout=out, stderr=subprocess.STDOUT,
                )
            except OSError as e:
                log.error("stage %s: %s did not start: %s", stage, program.name, e)
                raise self._failure(stage, None) from None
            assert proc.stdin is not None
            proc.stdin.close()
            try:
                while True:
                    try:
                        proc.wait(POLL_S)
                        break
                    except subprocess.TimeoutExpired:
                        if self.ctx.cancelled and not self.ctx.ignores_cancel:
                            _stop(proc)
                            self.ctx.check_cancelled()
            finally:
                if proc.poll() is None:
                    _stop(proc)
        if proc.returncode != 0:
            log.error("stage %s: %s exited with %s (log: tmp/av/logs/%s)", stage, program.name,
                      proc.returncode, log_path.name)
            raise self._failure(stage, proc.returncode)

    def _failure(self, stage: str, exit_code: int | None) -> TaskError:
        detail = {"stage": stage, "exit_code": exit_code}
        if self.pipeline == P.full and stage in pipeline.GPU_STAGES:
            return TaskError(
                E.gpu_failed, "The graphics card failed during the scan; it can be made again on the processor.",
                retryable=False, retry_on_cpu=True, detail=detail,
            )
        return TaskError(E.engine_failed, "The scan engine failed.", detail=detail)

    def expect(self, stage: str, path: Path) -> None:
        """A program said it succeeded; its output must be there."""
        if not path.exists():
            log.error("stage %s: exited 0 without writing %s", stage, path.name)
            raise self._failure(stage, 0)

    def run_blocks(self, stage: str, count: int, args_for: Any, label: str) -> None:
        done = 0
        for start, size in pipeline.blocks(count):
            self.run_program(stage, args_for(start, size), log_name=f"{stage}.{start:04d}")
            done += size
            self.report(done / count, f"{label}: {done} of {count} photos")

    # -------------------------------------------------------- stages

    def run(self) -> TaskResult:
        ctx = self.ctx
        photos = ctx.input("photos")
        if not isinstance(photos, list) or not photos:
            raise TaskError(E.input_missing, "No photos were given.")
        try:
            pack = locate(ctx.run.engine, ctx.engine_programs)
            self.pipeline = choose_pipeline(self.params.pipeline, ctx.run.tier, pack)
            pack.check_programs(pipeline.programs(self.pipeline))
        except EngineMissing as e:
            log.warning("no engine pack: %s", e.reason)
            raise TaskError(E.engine_missing, MISSING_MESSAGE, detail={"reason": e.reason}) from None
        self.pack = pack
        if self.pipeline != self.params.pipeline:
            log.info("running draft on the CPU: the %s tier has no full pipeline in this engine pack",
                     ctx.run.tier.value)
        self.stages = pipeline.STAGES[self.pipeline]
        self.weights = pipeline.WEIGHTS[self.pipeline]

        sizes = []
        for p in photos:
            try:
                sizes.append(formats.jpeg_size(p))
            except (OSError, formats.FormatError):
                raise TaskError(E.input_invalid, "A photo is not a JPEG this worker can read.") from None
        factor = pipeline.working_factor(max(max(s) for s in sizes), self.params.max_image_px, self.pipeline)
        for folder in self.work.folders():
            folder.mkdir(parents=True, exist_ok=True)
        cmd = self.commands = Commands(self.work, self.pipeline, self._photo_folder(photos), pack.sensor_db, factor)
        total = len(photos)

        self.begin("camera_init", "Reading the photos")
        self.run_program("camera_init", cmd.camera_init())
        self.expect("camera_init", self.work.camera_init)
        views = _read(self.work.camera_init).views

        self.begin("features", "Finding features and the card's markers")
        self.run_blocks("features", len(views), cmd.features, "Features")

        self.begin("card_check", "Checking the scale card is in view")
        markers_seen = self._markers_per_view(views)
        with_card = sum(
            1 for ids in markers_seen.values() if len(set(ids) & card.MARKERS.keys()) >= MIN_MARKERS_PER_PHOTO
        )
        log.info("card_check: %d of %d photos show at least %d markers", with_card, total, MIN_MARKERS_PER_PHOTO)
        if with_card < MIN_CARD_PHOTOS or with_card < MIN_CARD_SHARE * total:
            raise TaskError(
                E.scale_card_not_found,
                "The scale card was not seen well enough: too few photos show its markers.",
                detail={"stage": "card_check", "photos_with_card": with_card, "photos_total": total},
            )

        self.begin("image_matching", "Pairing the photos")
        self.run_program("image_matching", cmd.image_matching())
        self.expect("image_matching", self.work.image_pairs)

        self.begin("feature_matching", "Matching features between photos")
        self.run_program("feature_matching", cmd.feature_matching())

        self.begin("sfm", "Placing the cameras")
        self.run_program("sfm", cmd.sfm())
        self.expect("sfm", self.work.sfm)
        sfm = _read(self.work.sfm)
        registered = len(sfm.registered())
        log.info("sfm: %d of %d photos placed", registered, total)
        if registered < MIN_REGISTERED or registered < MIN_REGISTERED_SHARE * total:
            raise TaskError(
                E.too_few_photos_registered,
                "Too few photos could be placed: they need more overlap.",
                detail={"photos_registered": registered, "photos_total": total},
            )

        self.begin("scale", "Scaling to the card")
        positions = pipeline.card_positions(self.params.scale_bar_mm)
        placed = _marker_landmarks(sfm, markers_seen)
        span = card.span_mm(set(placed), self.params.scale_bar_mm)
        if len(placed) < card.MIN_MARKERS or span < card.MIN_SPAN_MM:
            raise TaskError(
                E.scale_card_not_found,
                "The scale card was not seen well enough: too few of its markers were placed.",
                detail={"stage": "scale", "markers_used": len(placed), "span_mm": round(span, 3)},
            )
        self.run_program("scale", cmd.scale(positions))
        self.expect("scale", self.work.scaled)
        scaled = _read(self.work.scaled)
        mm_per_unit = _mm_per_unit(sfm, scaled)
        markers = self._write_markers(scaled, markers_seen, positions, mm_per_unit)
        self._write_cameras()

        if self.pipeline == P.full:
            registered_views = len(scaled.registered())
            self.begin("dense_prep", "Preparing the photos for depth maps")
            self.run_program("dense_prep", cmd.dense_prep())
            self.begin("depth_maps", "Depth maps")
            self.run_blocks("depth_maps", registered_views, cmd.depth_maps, "Depth maps")
            self.begin("depth_filter", "Filtering the depth maps")
            self.run_blocks("depth_filter", registered_views, cmd.depth_filter, "Filtering depth maps")

        self.begin("meshing", "Building the mesh")
        self.run_program("meshing", cmd.meshing())
        self.expect("meshing", self.work.mesh)

        self.begin("mesh_filter", "Smoothing the mesh")
        self.run_program("mesh_filter", cmd.mesh_filter())
        self.expect("mesh_filter", self.work.mesh_filtered)

        self.begin("export", "Writing the mesh")
        try:
            vertices, faces = formats.read_obj(self.work.mesh_filtered)
        except formats.FormatError as e:
            log.error("export: %s", e)
            raise self._failure("export", 0) from None
        if len(faces) == 0:
            raise TaskError(E.mesh_empty, "The scan produced no surface.")
        formats.write_ply(ctx.out_dir / "mesh.ply", vertices, faces)
        self.end()

        data = models.WorkerReconstructData(
            photos_total=total,
            photos_registered=len(scaled.registered()),
            photos_with_card=with_card,
            pipeline=self.pipeline,
            mm_per_unit=mm_per_unit,
            vertices=len(vertices),
            faces=len(faces),
            stage_seconds=self.stage_seconds,
        )
        log.info("reconstructed: %d markers placed, %d faces", len(markers), len(faces))
        return TaskResult(
            data=data,
            outputs=[
                Output("mesh", "out/mesh.ply", "application/x-ply"),
                Output("cameras", "out/cameras.json", "application/json"),
                Output("markers", "out/markers.json", "application/json"),
            ],
        )

    # -------------------------------------------------------- helpers

    def _photo_folder(self, photos: list[Path]) -> Path:
        """A folder holding exactly the run's photos: their own folder when
        it holds nothing else, else copies under ``tmp/photos``."""
        folder = photos[0].parent
        if all(p.parent == folder for p in photos) and {p.name for p in folder.iterdir()} == {p.name for p in photos}:
            return folder
        target = self.ctx.tmp_dir / "photos"
        target.mkdir(exist_ok=True)
        for i, p in enumerate(photos, 1):
            shutil.copyfile(p, target / f"{i:04d}{p.suffix.lower()}")
        return target

    def _markers_per_view(self, views: dict[str, dict[str, Any]]) -> dict[str, list[int | None]]:
        """Each view's ``cctag3`` features, as marker IDs (``None`` for a feature that is not one)."""
        seen: dict[str, list[int | None]] = {}
        for view in views:
            path = self.work.features / f"{view}.{pipeline.MARKER_DESCRIBER}.desc"
            try:
                seen[view] = formats.read_cctag_ids(path) if path.exists() else []
            except (OSError, formats.FormatError) as e:
                log.warning("card_check: view %s: %s", view, e)
                seen[view] = []
        return seen

    def _write_markers(self, scaled: formats.SfM, seen: dict[str, list[int | None]],
                       positions: dict[int, tuple[float, float]], mm_per_unit: float) -> list[models.WorkerMarker]:
        placed = _marker_landmarks(scaled, seen)
        markers = [
            models.WorkerMarker(
                marker_id=i,
                card=[round(positions[i][0], 6), round(positions[i][1], 6)],
                point=[round(c, 6) for c in lm.point],
                views=len({v for v, _ in lm.observations}),
            )
            for i, lm in sorted(placed.items())
        ]
        doc = models.WorkerMarkers(
            card=models.WorkerScaleCard.v1, scale_bar_mm=self.params.scale_bar_mm,
            mm_per_unit=mm_per_unit, markers=markers,
        )
        (self.ctx.out_dir / "markers.json").write_text(doc.model_dump_json(), encoding="utf-8")
        return markers

    def _write_cameras(self) -> None:
        """The scaled SfM file without its landmarks, photo paths relative to the run folder."""
        raw = json.loads(self.work.scaled.read_text(encoding="utf-8"))
        cameras = {k: raw[k] for k in ("version", "views", "intrinsics", "poses") if k in raw}
        run_dir = self.ctx.run_dir.resolve()
        for view in cameras.get("views", []):
            path = view.get("path")
            if isinstance(path, str):
                try:
                    view["path"] = Path(path).resolve().relative_to(run_dir).as_posix()
                except ValueError:
                    view["path"] = Path(path).name
        (self.ctx.out_dir / "cameras.json").write_text(json.dumps(cameras), encoding="utf-8")


def _read(path: Path) -> formats.SfM:
    try:
        return formats.read_sfm(path)
    except formats.FormatError as e:
        log.error("%s", e)
        raise TaskError(E.engine_failed, "The scan engine wrote a file the worker cannot read.") from None


def _marker_landmarks(sfm: formats.SfM, seen: dict[str, list[int | None]]) -> dict[int, formats.Landmark]:
    """The card's markers the reconstruction placed: for each ID 0-11, the
    ``cctag3`` landmark seen most often whose observations name it."""
    best: dict[int, formats.Landmark] = {}
    for lm in sfm.landmarks:
        if lm.desc_type != pipeline.MARKER_DESCRIBER or not all(np.isfinite(lm.point)):
            continue
        ids: Counter[int] = Counter()
        for view, feature in lm.observations:
            features = seen.get(view, [])
            if 0 <= feature < len(features) and features[feature] is not None:
                ids[features[feature]] += 1
        if not ids:
            continue
        marker, _ = ids.most_common(1)[0]
        if marker not in card.MARKERS:
            continue
        if marker not in best or len(lm.observations) > len(best[marker].observations):
            best[marker] = lm
    return best


def _mm_per_unit(before: formats.SfM, after: formats.SfM) -> float:
    """The median ratio of the placed cameras' pairwise distances after and before ``scale``."""
    a, b = before.view_centres(), after.view_centres()
    common = sorted(set(a) & set(b))
    ratios = []
    for i, u in enumerate(common):
        for v in common[i + 1:]:
            d = float(np.linalg.norm(a[u] - a[v]))
            if d > 1e-12:
                ratios.append(float(np.linalg.norm(b[u] - b[v])) / d)
    if not ratios:
        raise TaskError(E.engine_failed, "The scan engine placed too few cameras to scale.",
                        detail={"stage": "scale", "exit_code": 0})
    return round(median(ratios), 9)


def _child_env(pack: EnginePack) -> dict[str, str]:
    """The worker's own environment (the host built it from nothing), with
    the pack's programs first on ``PATH`` and ``ALICEVISION_ROOT`` set."""
    env = dict(os.environ)
    env["PATH"] = os.pathsep.join([str(pack.programs), env.get("PATH", "")])
    env["ALICEVISION_ROOT"] = str(pack.root)
    return env


def _stop(proc: subprocess.Popen[bytes]) -> None:
    proc.terminate()
    try:
        proc.wait(KILL_GRACE_S)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait()


def reconstruct(ctx: RunContext) -> TaskResult:
    return _Run(ctx).run()
