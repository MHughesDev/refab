"""Makes the mesh worker's fixtures (P1-07). Run from the repository root:

    uv run python services/workers/tests/fixtures/mesh/make_fixtures.py

Deterministic (a fixed seed). The files stand in for what the engine pack's
``photogrammetry.reconstruct`` writes (``worker-protocol.md``): a mesh as PLY
in mm in the scale card's frame, with the card and the table under the
object, and the placed markers as JSON.

- ``box_scan.ply``: a 50 × 30 × 20 mm box standing on the card's free area
  (its corner at (65, 105, 0)), joined to a 200 × 260 mm slab for the card
  and the table, tessellated to 4 mm, every vertex moved by noise (σ 0.05
  mm), three small holes punched in the box, and a loose speck floating
  above it. The underside of the box is not in the mesh, as in a scan.
- ``markers_<band>.json``: the 12 markers of card v1 with reconstructed
  centres for each confidence band, a refusal and too few markers.
- ``open_cup.stl``: an uploaded model with its top missing (for ``mesh.prepare``).
"""

from __future__ import annotations

import json
import struct
from pathlib import Path

import manifold3d as mf
import numpy as np

HERE = Path(__file__).parent
SEED = 7

# photos-to-cad.md, "The scale card", layout version 1: marker ID -> centre (mm).
CARD_V1 = {
    0: (15, 15), 1: (65, 15), 2: (115, 15), 3: (165, 15),
    4: (15, 225), 5: (65, 225), 6: (115, 225), 7: (165, 225),
    8: (15, 85), 9: (15, 155), 10: (165, 85), 11: (165, 155),
}

BOX_MIN = (65.0, 105.0, 0.0)
BOX_SIZE = (50.0, 30.0, 20.0)


def manifold_arrays(m: mf.Manifold) -> tuple[np.ndarray, np.ndarray]:
    mesh = m.to_mesh()
    return np.asarray(mesh.vert_properties, dtype=np.float64)[:, :3], np.asarray(mesh.tri_verts, dtype=np.int64)


def write_ply(path: Path, v: np.ndarray, f: np.ndarray) -> None:
    header = (
        "ply\nformat binary_little_endian 1.0\ncomment fake engine pack output (P1-07 fixture)\n"
        f"element vertex {len(v)}\nproperty float x\nproperty float y\nproperty float z\n"
        f"element face {len(f)}\nproperty list uchar int vertex_indices\nend_header\n"
    ).encode()
    faces = np.zeros(len(f), dtype=[("n", "u1"), ("i", "<i4", 3)])
    faces["n"] = 3
    faces["i"] = f
    path.write_bytes(header + v.astype("<f4").tobytes() + faces.tobytes())


def write_stl(path: Path, v: np.ndarray, f: np.ndarray) -> None:
    rec = np.zeros(len(f), dtype=[("n", "<f4", 3), ("v", "<f4", (3, 3)), ("a", "<u2")])
    rec["v"] = v[f]
    path.write_bytes(b"P1-07 fixture".ljust(80, b" ") + struct.pack("<I", len(f)) + rec.tobytes())


def box_scan(rng: np.random.Generator) -> tuple[np.ndarray, np.ndarray]:
    slab = mf.Manifold.cube([200.0, 260.0, 2.0]).translate([-10.0, -10.0, -2.0])
    box = mf.Manifold.cube([BOX_SIZE[0], BOX_SIZE[1], BOX_SIZE[2] + 1.0]).translate(
        [BOX_MIN[0], BOX_MIN[1], -1.0])
    v, f = manifold_arrays((slab + box).refine_to_length(4.0))
    # A scan sees no underside: drop the slab's bottom and sides.
    tri = v[f]
    f = f[~(tri[:, :, 2] < -0.5).all(axis=1)]
    v = v + rng.normal(0.0, 0.05, v.shape)
    # Three small holes in the box (top, front, right).
    for c in ((90.0, 120.0, 20.0), (80.0, 105.0, 10.0), (115.0, 125.0, 12.0)):
        f = f[np.linalg.norm(v[f].mean(axis=1) - c, axis=1) > 2.5]
    # A loose speck floating above the box (noise the cleanup drops).
    sv, sf = manifold_arrays(mf.Manifold.cube([1.0, 1.0, 1.0]).translate([88.0, 118.0, 40.0]))
    f = np.concatenate([f, sf + len(v)])
    v = np.concatenate([v, sv])
    return v, f


def markers(rng: np.random.Generator, noise_xy: float, noise_z: float, ids=CARD_V1, scale: float = 1.0,
            bend: float = 0.0) -> dict:
    out = []
    for marker_id in ids:
        x, y = CARD_V1[marker_id]
        point = [x * scale + rng.normal(0, noise_xy), y * scale + rng.normal(0, noise_xy),
                 rng.normal(0, noise_z) + bend * ((x - 90) / 90) ** 2]
        out.append({"marker_id": marker_id, "card": [float(x), float(y)], "point": point,
                    "views": int(rng.integers(8, 40))})
    return {"card": "v1", "scale_bar_mm": 100.0, "mm_per_unit": 41.7, "markers": out}


def open_cup() -> tuple[np.ndarray, np.ndarray]:
    outer = mf.Manifold.cylinder(30.0, 20.0, 20.0, 48)
    inner = mf.Manifold.cylinder(30.0, 17.0, 17.0, 48).translate([0.0, 0.0, 3.0])
    v, f = manifold_arrays(outer - inner)
    # Cut the rim off: the faces at the top become one open loop.
    tri = v[f]
    f = f[~(tri[:, :, 2] > 29.99).all(axis=1)]
    return v, f


def main() -> None:
    rng = np.random.default_rng(SEED)
    write_ply(HERE / "box_scan.ply", *box_scan(rng))
    sets = {
        "high": markers(rng, 0.05, 0.05),
        "medium": markers(rng, 0.6, 0.4, ids=[0, 3, 4, 7, 8, 11]),
        "low": markers(rng, 4.0, 2.0, ids=[0, 3, 4, 7, 9, 10]),
        "inconsistent": markers(rng, 0.05, 0.05, bend=12.0),
        "too_few": markers(rng, 0.05, 0.05, ids=[0, 1, 8]),
        "off_scale": markers(rng, 0.05, 0.05, scale=1.05),
    }
    for name, data in sets.items():
        (HERE / f"markers_{name}.json").write_text(json.dumps(data, indent=1) + "\n")
    write_stl(HERE / "open_cup.stl", *open_cup())


if __name__ == "__main__":
    main()
