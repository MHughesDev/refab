"""The reconstruction pipelines: stages, programs and command lines.

``photos-to-cad.md``, "Reconstruction". Two pipelines over AliceVision 3.3.x's
command-line programs from the engine pack:

- ``full`` (``cuda``): features (SIFT on the GPU), matching, structure from
  motion, scale to the card, depth maps on the GPU, meshing from the depth
  maps;
- ``draft`` (``cpu``): the same up to the scale, then meshing from the sparse
  points only.

This module only says what runs; ``tasks`` runs it. The command lines follow
AliceVision 3.3.7's options as Meshroom's node definitions pass them; every
SfM file is JSON (``.sfm``).
"""

from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path

from ..protocol import models
from . import card

P = models.WorkerPipeline

COMMON_STAGES = ("camera_init", "features", "card_check", "image_matching", "feature_matching", "sfm", "scale")
DENSE_STAGES = ("dense_prep", "depth_maps", "depth_filter")
MESH_STAGES = ("meshing", "mesh_filter", "export")

STAGES: dict[models.WorkerPipeline, tuple[str, ...]] = {
    P.full: COMMON_STAGES + DENSE_STAGES + MESH_STAGES,
    P.draft: COMMON_STAGES + MESH_STAGES,
}
"""Each pipeline's stages, in order (``worker-protocol.md``, "Tasks")."""

GPU_STAGES = frozenset({"features", "depth_maps", "depth_filter"})
"""The stages of a ``full`` run that use the GPU: any of them failing is ``gpu_failed``."""

WEIGHTS: dict[models.WorkerPipeline, dict[str, float]] = {
    P.full: {
        "camera_init": 1, "features": 10, "card_check": 1, "image_matching": 2, "feature_matching": 10,
        "sfm": 15, "scale": 2, "dense_prep": 3, "depth_maps": 30, "depth_filter": 8, "meshing": 12,
        "mesh_filter": 3, "export": 3,
    },
    P.draft: {
        "camera_init": 2, "features": 15, "card_check": 1, "image_matching": 3, "feature_matching": 15,
        "sfm": 30, "scale": 3, "meshing": 20, "mesh_filter": 5, "export": 6,
    },
}
"""Each stage's share of the run, for ``progress``'s fraction (a guess until real runs are timed)."""

PROGRAMS: dict[str, str] = {
    "camera_init": "aliceVision_cameraInit",
    "features": "aliceVision_featureExtraction",
    "image_matching": "aliceVision_imageMatching",
    "feature_matching": "aliceVision_featureMatching",
    "sfm": "aliceVision_incrementalSfM",
    "scale": "aliceVision_sfmTransform",
    "dense_prep": "aliceVision_prepareDenseScene",
    "depth_maps": "aliceVision_depthMapEstimation",
    "depth_filter": "aliceVision_depthMapFiltering",
    "meshing": "aliceVision_meshing",
    "mesh_filter": "aliceVision_meshFiltering",
}
"""The program each stage runs (``card_check`` and ``export`` are the worker's own)."""

MAX_PX: dict[models.WorkerPipeline, int] = {P.full: 3200, P.draft: 2000}
"""The working size's limit per pipeline (long edge, px)."""

DESCRIBERS = "dspsift,cctag3"
MARKER_DESCRIBER = "cctag3"


def programs(pipeline: models.WorkerPipeline) -> list[str]:
    """The programs a pipeline runs."""
    return [PROGRAMS[s] for s in STAGES[pipeline] if s in PROGRAMS]


def blocks(count: int) -> list[tuple[int, int]]:
    """``(rangeStart, rangeSize)`` blocks over ``count`` photos: about ten,
    of at least 4 photos, so progress can say how many are done."""
    size = max(4, -(-count // 10))
    return [(start, min(size, count - start)) for start in range(0, count, size)]


def working_factor(long_edge_px: int, max_image_px: int, pipeline: models.WorkerPipeline) -> int:
    """The smallest power of two that brings ``long_edge_px`` within the
    pipeline's limit (or ``max_image_px`` when lower; 0 means the limit)."""
    limit = MAX_PX[pipeline] if max_image_px <= 0 else min(max_image_px, MAX_PX[pipeline])
    f = 1
    while long_edge_px / f > limit:
        f *= 2
    return f


def describer_quality(factor: int) -> str:
    """``--describerQuality`` for a working factor: SIFT's first octave at
    full, half or a quarter size."""
    return {1: "normal", 2: "medium"}.get(factor, "low")


@dataclass(frozen=True)
class Work:
    """The files of one run, under ``tmp/av``."""

    root: Path

    @property
    def camera_init(self) -> Path:
        return self.root / "cameraInit.sfm"

    @property
    def features(self) -> Path:
        return self.root / "features"

    @property
    def image_pairs(self) -> Path:
        return self.root / "imageMatches.txt"

    @property
    def matches(self) -> Path:
        return self.root / "matches"

    @property
    def sfm(self) -> Path:
        return self.root / "sfm.sfm"

    @property
    def scaled(self) -> Path:
        return self.root / "sfm_scaled.sfm"

    @property
    def dense(self) -> Path:
        return self.root / "dense"

    @property
    def depth_maps(self) -> Path:
        return self.root / "depthMaps"

    @property
    def depth_filtered(self) -> Path:
        return self.root / "depthMapsFiltered"

    @property
    def dense_cloud(self) -> Path:
        return self.root / "densePointCloud.sfm"

    @property
    def mesh(self) -> Path:
        return self.root / "mesh.obj"

    @property
    def mesh_filtered(self) -> Path:
        return self.root / "mesh_filtered.obj"

    @property
    def logs(self) -> Path:
        return self.root / "logs"

    def folders(self) -> list[Path]:
        return [self.root, self.features, self.matches, self.dense, self.depth_maps, self.depth_filtered, self.logs]


@dataclass(frozen=True)
class Commands:
    """Each stage's arguments (after the program's path)."""

    work: Work
    pipeline: models.WorkerPipeline
    photos: Path
    sensor_db: Path
    factor: int = 1

    @property
    def on_gpu(self) -> bool:
        return self.pipeline == P.full

    def camera_init(self) -> list[str]:
        return [
            "--imageFolder", str(self.photos),
            "--sensorDatabase", str(self.sensor_db),
            "--defaultFieldOfView", "45.0",
            "--groupCameraFallback", "folder",
            "--allowedCameraModels", "pinhole,radial1,radial3,brown,fisheye4,fisheye1",
            "--useInternalWhiteBalance", "1",
            "--viewIdMethod", "metadata",
            "--allowSingleView", "1",
            "--output", str(self.work.camera_init),
            "--verboseLevel", "info",
        ]

    def features(self, start: int, size: int) -> list[str]:
        return [
            "--input", str(self.work.camera_init),
            "--output", str(self.work.features),
            "--describerTypes", DESCRIBERS,
            "--describerPreset", "normal",
            "--describerQuality", describer_quality(self.factor),
            "--contrastFiltering", "GridSort",
            "--gridFiltering", "1",
            "--workingColorSpace", "sRGB",
            "--forceCpuExtraction", "0" if self.on_gpu else "1",
            "--maxThreads", "0",
            "--rangeStart", str(start),
            "--rangeSize", str(size),
            "--verboseLevel", "info",
        ]

    def image_matching(self) -> list[str]:
        return [
            "--input", str(self.work.camera_init),
            "--featuresFolders", str(self.work.features),
            "--method", "Exhaustive",
            "--output", str(self.work.image_pairs),
            "--verboseLevel", "info",
        ]

    def feature_matching(self) -> list[str]:
        return [
            "--input", str(self.work.camera_init),
            "--featuresFolders", str(self.work.features),
            "--imagePairsList", str(self.work.image_pairs),
            "--describerTypes", DESCRIBERS,
            "--photometricMatchingMethod", "ANN_L2",
            "--geometricEstimator", "acransac",
            "--geometricFilterType", "fundamental_matrix",
            "--distanceRatio", "0.8",
            "--maxIteration", "50000",
            "--guidedMatching", "0",
            "--output", str(self.work.matches),
            "--verboseLevel", "info",
        ]

    def sfm(self) -> list[str]:
        return [
            "--input", str(self.work.camera_init),
            "--featuresFolders", str(self.work.features),
            "--matchesFolders", str(self.work.matches),
            "--describerTypes", DESCRIBERS,
            "--output", str(self.work.sfm),
            "--verboseLevel", "info",
        ]

    def scale(self, positions: dict[int, tuple[float, float]]) -> list[str]:
        markers = [f"{i}:{x:.4f},{y:.4f},0" for i, (x, y) in sorted(positions.items())]
        return [
            "--input", str(self.work.sfm),
            "--output", str(self.work.scaled),
            "--method", "from_markers",
            "--markers", *markers,
            "--applyScale", "1",
            "--applyRotation", "1",
            "--applyTranslation", "1",
            "--verboseLevel", "info",
        ]

    def dense_prep(self) -> list[str]:
        return [
            "--input", str(self.work.scaled),
            "--output", str(self.work.dense),
            "--outputFileType", "exr",
            "--saveMetadata", "1",
            "--verboseLevel", "info",
        ]

    def depth_maps(self, start: int, size: int) -> list[str]:
        return [
            "--input", str(self.work.scaled),
            "--imagesFolder", str(self.work.dense),
            "--output", str(self.work.depth_maps),
            "--downscale", str(max(2, self.factor)),
            "--rangeStart", str(start),
            "--rangeSize", str(size),
            "--verboseLevel", "info",
        ]

    def depth_filter(self, start: int, size: int) -> list[str]:
        return [
            "--input", str(self.work.scaled),
            "--depthMapsFolder", str(self.work.depth_maps),
            "--output", str(self.work.depth_filtered),
            "--rangeStart", str(start),
            "--rangeSize", str(size),
            "--verboseLevel", "info",
        ]

    def meshing(self) -> list[str]:
        dense = ["--depthMapsFolder", str(self.work.depth_filtered)] if self.pipeline == P.full else []
        return [
            "--input", str(self.work.scaled),
            *dense,
            "--output", str(self.work.dense_cloud),
            "--outputMesh", str(self.work.mesh),
            "--verboseLevel", "info",
        ]

    def mesh_filter(self) -> list[str]:
        return [
            "--inputMesh", str(self.work.mesh),
            "--outputMesh", str(self.work.mesh_filtered),
            "--verboseLevel", "info",
        ]


def card_positions(scale_bar_mm: float) -> dict[int, tuple[float, float]]:
    """``scale``'s targets: the card's marker positions times ``scale_bar_mm / 100``."""
    return card.positions(scale_bar_mm)
