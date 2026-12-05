"""A fake AliceVision for the photogrammetry worker's tests (P1-06).

Each program of the fake engine pack is a small script that calls ``main``
with its own name. A program records its call (name and arguments) in
``<pack>/calls.jsonl`` and writes what the real program would, in
AliceVision's formats, from a known scene:

- the card printed at ``print_scale`` (1.0: true to size), its markers at
  the layout table's positions, a 40 x 40 x 30 mm box standing on it;
- the engine's own frame, a similarity away from the card's
  (``card_mm = s * R @ u + t``), so the worker's scale really has to be found;
- the photos, of which the first ``photos_with_markers`` show the markers,
  ``registered`` are placed by structure from motion, and ``placed_markers``
  become landmarks (plus a marker off the card and a weaker duplicate).

``<pack>/fake.json`` sets these; ``fail`` (program name to exit code) makes
a program fail and ``sleep`` (program name to seconds) makes it slow. The
outputs are synthetic until a real run is recorded.
"""

from __future__ import annotations

import json
import os
import struct
import sys
from pathlib import Path
from typing import Any

from refab_workers.photogrammetry import card

# NumPy is imported only by the programs that need it: most calls stay quick.
np: Any = None


def _numpy() -> None:
    global np
    if np is None:
        import numpy

        np = numpy


def _jpeg_size(path: Path) -> tuple[int, int]:
    """The size in a test photo's SOF0 (the fake's own reader, not the worker's)."""
    data = path.read_bytes()
    i = data.index(b"\xff\xc0")
    height, width = struct.unpack(">HH", data[i + 5 : i + 9])
    return width, height


def _write_desc(path: Path, ids: list[int]) -> None:
    out = bytearray(struct.pack("<Q", len(ids)))
    for marker in ids:
        desc = bytearray(128)
        desc[marker] = 255
        out += desc
    path.write_bytes(bytes(out))


def _read_desc(path: Path) -> list[int]:
    data = path.read_bytes()
    (count,) = struct.unpack("<Q", data[:8])
    return [data[8 + 128 * i : 8 + 128 * (i + 1)].index(255) for i in range(count)]

DEFAULTS = {
    "photos_with_markers": None,  # all
    "markers_per_photo": list(range(12)),
    "registered": None,  # all
    "placed_markers": list(range(12)),
    "print_scale": 1.0,
    "fail": {},
    "sleep": {},  # program name to seconds, before it does anything
    "units_per_mm": 0.0123,
    "rotation_deg": 37.0,
    "translation": [4.0, -2.5, 1.25],
}

BOX = ((70.0, 100.0, 0.0), (110.0, 140.0, 30.0))
"""The object on the card, mm in the card's frame (as printed at 100 %)."""


def _config(pack: Path) -> dict:
    cfg = dict(DEFAULTS)
    path = pack / "fake.json"
    if path.exists():
        cfg.update(json.loads(path.read_text()))
    return cfg


def _truth(cfg: dict) -> tuple[float, Any, Any]:
    """``card_mm = s * R @ u + t``: s mm per engine unit."""
    a = np.radians(cfg["rotation_deg"])
    # A rotation about a tilted axis, so no axis of the engine's frame lines up with the card's.
    axis = np.array([0.3, -0.5, 0.8])
    axis /= np.linalg.norm(axis)
    k = np.array([[0, -axis[2], axis[1]], [axis[2], 0, -axis[0]], [-axis[1], axis[0], 0]])
    r = np.eye(3) + np.sin(a) * k + (1 - np.cos(a)) * k @ k
    return 1.0 / cfg["units_per_mm"], r, np.array(cfg["translation"], dtype=float)


def _to_engine(cfg: dict, p_mm: Any) -> Any:
    s, r, t = _truth(cfg)
    return (r.T @ (np.asarray(p_mm, dtype=float) - t)) / s


def _arg(args: list[str], name: str, default: str | None = None) -> str | None:
    if name in args:
        return args[args.index(name) + 1]
    return default


def _multi(args: list[str], name: str) -> list[str]:
    i = args.index(name) + 1
    out = []
    while i < len(args) and not args[i].startswith("--"):
        out.append(args[i])
        i += 1
    return out


def _s(x: float) -> str:
    return repr(float(x))


def _write_sfm(path: Path, raw: dict) -> None:
    path.write_text(json.dumps(raw, indent=1))


def _view_ids(sfm: dict) -> list[str]:
    return sorted((v["viewId"] for v in sfm["views"]), key=int)


# ------------------------------------------------------------ programs


def camera_init(cfg: dict, args: list[str]) -> None:
    folder = Path(_arg(args, "--imageFolder"))
    photos = sorted(p for p in folder.iterdir() if p.suffix.lower() in (".jpg", ".jpeg"))
    views = []
    for i, p in enumerate(photos):
        w, h = _jpeg_size(p)
        views.append({"viewId": str(1000 + i), "poseId": str(1000 + i), "frameId": str(i), "intrinsicId": "1",
                      "path": str(p), "width": str(w), "height": str(h),
                      "metadata": {"Make": "Fake", "Model": "Phone"}})
    raw = {"version": ["1", "2", "6"], "views": views,
           "intrinsics": [{"intrinsicId": "1", "width": views[0]["width"], "height": views[0]["height"],
                           "type": "radial3", "pxFocalLength": ["3000", "3000"]}],
           "poses": [], "structure": []}
    _write_sfm(Path(_arg(args, "--output")), raw)


def _markers_for(cfg: dict, index: int) -> list[int]:
    limit = cfg["photos_with_markers"]
    if limit is not None and index >= limit:
        return []
    # Each photo also holds one detection that is not a valid marker ID on the card (20).
    return list(cfg["markers_per_photo"]) + [20]


def feature_extraction(cfg: dict, args: list[str]) -> None:
    sfm = json.loads(Path(_arg(args, "--input")).read_text())
    out = Path(_arg(args, "--output"))
    start, size = int(_arg(args, "--rangeStart", "0")), int(_arg(args, "--rangeSize", "100000"))
    for index, view in enumerate(_view_ids(sfm)):
        if not start <= index < start + size:
            continue
        (out / f"{view}.dspsift.feat").write_text("10.0 10.0 1.0 0.0\n")
        (out / f"{view}.dspsift.desc").write_bytes(b"\x01" + bytes(7) + bytes(128))
        ids = _markers_for(cfg, index)
        (out / f"{view}.cctag3.feat").write_text("".join(f"{100 + 10 * i}.0 50.0 1.0 0.0\n" for i in ids))
        _write_desc(out / f"{view}.cctag3.desc", ids)


def image_matching(cfg: dict, args: list[str]) -> None:
    sfm = json.loads(Path(_arg(args, "--input")).read_text())
    views = _view_ids(sfm)
    Path(_arg(args, "--output")).write_text(
        "".join(f"{a} {' '.join(views[i + 1:])}\n" for i, a in enumerate(views[:-1]))
    )


def feature_matching(cfg: dict, args: list[str]) -> None:
    (Path(_arg(args, "--output")) / "0.matches.txt").write_text("")


def incremental_sfm(cfg: dict, args: list[str]) -> None:
    _numpy()
    sfm = json.loads(Path(_arg(args, "--input")).read_text())
    views = _view_ids(sfm)
    registered = views[: cfg["registered"]] if cfg["registered"] is not None else views
    scale = cfg["print_scale"]
    poses = []
    for i, view in enumerate(registered):
        a = 2 * np.pi * i / len(registered)
        centre_mm = np.array([90 + 300 * np.cos(a), 120 + 300 * np.sin(a), 250.0 + 20 * (i % 3)])
        u = _to_engine(cfg, centre_mm)
        poses.append({"poseId": view, "pose": {"transform": {"rotation": [_s(x) for x in np.eye(3).ravel()],
                                                             "center": [_s(x) for x in u]}, "locked": "0"}})
    structure = []
    seen_by = [(i, v) for i, v in enumerate(views) if v in registered and _markers_for(cfg, i)]

    def observations(marker: int, limit: int | None = None) -> list[dict]:
        obs = []
        for index, view in seen_by[:limit]:
            ids = _markers_for(cfg, index)
            if marker in ids:
                obs.append({"observationId": view, "featureId": str(ids.index(marker)), "x": ["1.0", "2.0"],
                            "scale": "1.0"})
        return obs

    lid = 0
    for marker in cfg["placed_markers"]:
        x, y = card.MARKERS[marker]
        u = _to_engine(cfg, np.array([x * scale, y * scale, 0.0]))
        structure.append({"landmarkId": str(lid), "descType": "cctag3", "color": ["255", "255", "255"],
                          "X": [_s(c) for c in u], "observations": observations(marker)})
        lid += 1
    if cfg["placed_markers"]:
        # A weaker duplicate of the first marker, far off: the worker keeps the one seen most.
        marker = cfg["placed_markers"][0]
        u = _to_engine(cfg, np.array([500.0, 500.0, 50.0]))
        structure.append({"landmarkId": str(lid), "descType": "cctag3", "color": ["0", "0", "0"],
                          "X": [_s(c) for c in u], "observations": observations(marker, 2)[:2]})
        lid += 1
    # A marker that is not on the card (ID 20), and an ordinary point.
    u = _to_engine(cfg, np.array([-40.0, -40.0, 0.0]))
    structure.append({"landmarkId": str(lid), "descType": "cctag3", "color": ["0", "0", "0"],
                      "X": [_s(c) for c in u], "observations": observations(20)})
    u = _to_engine(cfg, np.array([90.0, 120.0, 30.0]))
    structure.append({"landmarkId": str(lid + 1), "descType": "dspsift", "color": ["9", "9", "9"],
                      "X": [_s(c) for c in u],
                      "observations": [{"observationId": v, "featureId": "0", "x": ["1", "1"], "scale": "1"}
                                       for v in registered[:3]]})
    sfm["poses"] = poses
    sfm["structure"] = structure
    _write_sfm(Path(_arg(args, "--output")), sfm)


def _umeyama(src: Any, dst: Any) -> tuple[float, Any, Any]:
    mu_s, mu_d = src.mean(0), dst.mean(0)
    a, b = src - mu_s, dst - mu_d
    u, d, vt = np.linalg.svd(b.T @ a / len(src))
    sign = np.eye(3)
    if np.linalg.det(u) * np.linalg.det(vt) < 0:
        sign[2, 2] = -1
    r = u @ sign @ vt
    s = np.trace(np.diag(d) @ sign) / (a ** 2).sum(1).mean()
    return s, r, mu_d - s * r @ mu_s


def sfm_transform(cfg: dict, args: list[str]) -> None:
    _numpy()
    src_path = Path(_arg(args, "--input"))
    raw = json.loads(src_path.read_text())
    targets = {}
    for item in _multi(args, "--markers"):
        marker, xyz = item.split(":")
        targets[int(marker)] = np.array([float(c) for c in xyz.split(",")])
    feats = Path(_arg(args, "--input")).parent / "features"
    src, dst = [], []
    for lm in raw["structure"]:
        if lm["descType"] != "cctag3" or len(lm["observations"]) < 3:
            continue
        o = lm["observations"][0]
        ids = _read_desc(feats / f"{o['observationId']}.cctag3.desc")
        marker = ids[int(o["featureId"])]
        if marker in targets:
            src.append([float(c) for c in lm["X"]])
            dst.append(targets[marker])
    if len(src) < 3:
        print("sfmTransform: not enough markers", file=sys.stderr)
        sys.exit(1)
    s, r, t = _umeyama(np.array(src), np.array(dst))

    def move(p: list[str]) -> list[str]:
        return [_s(c) for c in s * r @ np.array([float(c) for c in p]) + t]

    for pose in raw["poses"]:
        pose["pose"]["transform"]["center"] = move(pose["pose"]["transform"]["center"])
    for lm in raw["structure"]:
        lm["X"] = move(lm["X"])
    raw["fakeTransform"] = {"s": s, "R": r.tolist(), "t": t.tolist()}
    _write_sfm(Path(_arg(args, "--output")), raw)


def prepare_dense_scene(cfg: dict, args: list[str]) -> None:
    raw = json.loads(Path(_arg(args, "--input")).read_text())
    for pose in raw["poses"]:
        (Path(_arg(args, "--output")) / f"{pose['poseId']}.exr").write_bytes(b"fake")


def depth_map(cfg: dict, args: list[str]) -> None:
    out = Path(_arg(args, "--output"))
    start = _arg(args, "--rangeStart", "0")
    (out / f"block{start}_depthMap.exr").write_bytes(b"fake")


def meshing(cfg: dict, args: list[str]) -> None:
    _numpy()
    raw = json.loads(Path(_arg(args, "--input")).read_text())
    move = raw.get("fakeTransform")
    scale = cfg["print_scale"]
    (x0, y0, z0), (x1, y1, z1) = BOX
    corners = [(x, y, z) for z in (z0, z1) for y in (y0, y1) for x in (x0, x1)]
    plate = [(0, 0, 0), (180, 0, 0), (180, 240, 0), (0, 240, 0)]
    lines = []
    for p in corners + plate:
        u = _to_engine(cfg, np.array(p, dtype=float) * scale)
        if move:
            u = move["s"] * np.array(move["R"]) @ u + np.array(move["t"])
        lines.append("v " + " ".join(f"{c:.9f}" for c in u))
    # Quads (fanned by the worker): the box's six sides, then the card (indices 9-12).
    quads = [(1, 3, 4, 2), (5, 6, 8, 7), (1, 2, 6, 5), (3, 7, 8, 4), (1, 5, 7, 3), (2, 4, 8, 6), (9, 10, 11, 12)]
    lines += [f"f {a}/{a} {b}/{b} {c}/{c} {d}/{d}" for a, b, c, d in quads]
    Path(_arg(args, "--outputMesh")).write_text("# fake meshing\n" + "\n".join(lines) + "\n")
    Path(_arg(args, "--output")).write_text(json.dumps(raw))


def mesh_filtering(cfg: dict, args: list[str]) -> None:
    Path(_arg(args, "--outputMesh")).write_text(Path(_arg(args, "--inputMesh")).read_text())


PROGRAMS = {
    "aliceVision_cameraInit": camera_init,
    "aliceVision_featureExtraction": feature_extraction,
    "aliceVision_imageMatching": image_matching,
    "aliceVision_featureMatching": feature_matching,
    "aliceVision_incrementalSfM": incremental_sfm,
    "aliceVision_sfmTransform": sfm_transform,
    "aliceVision_prepareDenseScene": prepare_dense_scene,
    "aliceVision_depthMapEstimation": depth_map,
    "aliceVision_depthMapFiltering": depth_map,
    "aliceVision_meshing": meshing,
    "aliceVision_meshFiltering": mesh_filtering,
}


def main(pack: str, program: str, args: list[str]) -> None:
    root = Path(pack)
    cfg = _config(root)
    with open(root / "calls.jsonl", "a") as f:
        f.write(json.dumps({"program": program, "args": args,
                            "alicevision_root": os.environ.get("ALICEVISION_ROOT")}) + "\n")
    print(f"{program}: fake AliceVision")
    if program in cfg["sleep"]:
        import time

        time.sleep(float(cfg["sleep"][program]))
    code = cfg["fail"].get(program)
    if code is not None:
        print(f"{program}: CUDA error: out of memory (fake failure)", file=sys.stderr)
        sys.exit(int(code))
    PROGRAMS[program](cfg, args)
