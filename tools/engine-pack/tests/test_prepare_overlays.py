"""Unit tests of prepare_overlays.py against fake vcpkg and AliceVision checkouts (P1-15)."""

from __future__ import annotations

import io
import sys
import tempfile
import unittest
from contextlib import redirect_stderr
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))

import prepare_overlays as po  # noqa: E402

OPENBLAS = """vcpkg_cmake_configure(
    OPTIONS
        -DBUILD_WITHOUT_LAPACK=ON
)
vcpkg_install_copyright(FILE_LIST "${SOURCE_PATH}/LICENSE")
"""

GEOGRAM = """vcpkg_cmake_configure(
    OPTIONS
        -DGEOGRAM_WITH_VORPALINE=OFF
)
"""


class Prepare(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        self.vcpkg = root / "vcpkg"
        self.av = root / "av"
        self.out = root / "out"
        self.port(self.vcpkg / "ports" / "openblas", OPENBLAS)
        self.port(self.vcpkg / "ports" / "geogram", GEOGRAM)
        for name in po.ALICEVISION_PORTS:
            self.port(self.av / "vcpkg" / "overlay_ports" / name, f"# {name}\n")

    def tearDown(self):
        self.tmp.cleanup()

    def port(self, folder: Path, portfile: str):
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "portfile.cmake").write_text(portfile)
        (folder / "vcpkg.json").write_text("{}")

    def test_makes_every_overlay_with_the_patches(self):
        made = po.prepare(self.vcpkg, self.av, self.out)
        self.assertIn("lapack: Refab", made)
        self.assertIn("openblas: vcpkg, patched", made)
        self.assertIn("geogram: vcpkg, patched", made)
        for name in po.ALICEVISION_PORTS:
            self.assertIn(f"{name}: AliceVision", made)
        openblas = (self.out / "openblas" / "portfile.cmake").read_text()
        self.assertIn("-DBUILD_WITHOUT_LAPACK=OFF", openblas)
        self.assertIn("-DC_LAPACK=ON", openblas)
        self.assertNotIn("-DBUILD_WITHOUT_LAPACK=ON", openblas)
        self.assertIn("lapack-netlib/LICENSE", openblas)
        geogram = (self.out / "geogram" / "portfile.cmake").read_text()
        for flag in ("TETGEN", "TRIANGLE", "HLBFGS", "LUA"):
            self.assertIn(f"-DGEOGRAM_WITH_{flag}=OFF", geogram)
        self.assertTrue((self.out / "lapack" / "vcpkg-cmake-wrapper.cmake").is_file())
        # the checkouts themselves are untouched
        self.assertEqual((self.vcpkg / "ports" / "openblas" / "portfile.cmake").read_text(), OPENBLAS)

    def test_rerun_replaces_the_output(self):
        po.prepare(self.vcpkg, self.av, self.out)
        (self.out / "stale").mkdir()
        po.prepare(self.vcpkg, self.av, self.out)
        self.assertFalse((self.out / "stale").exists())

    def test_patch_text_missing_fails(self):
        (self.vcpkg / "ports" / "geogram" / "portfile.cmake").write_text("vcpkg_cmake_configure()\n")
        with self.assertRaisesRegex(po.PatchError, "geogram/portfile.cmake: expected .* found it 0 times"):
            po.prepare(self.vcpkg, self.av, self.out)

    def test_patch_text_twice_fails(self):
        (self.vcpkg / "ports" / "geogram" / "portfile.cmake").write_text(GEOGRAM + GEOGRAM)
        with self.assertRaisesRegex(po.PatchError, "found it 2 times"):
            po.prepare(self.vcpkg, self.av, self.out)

    def test_missing_upstream_port_fails(self):
        (self.vcpkg / "ports" / "openblas" / "portfile.cmake").unlink()
        (self.vcpkg / "ports" / "openblas" / "vcpkg.json").unlink()
        (self.vcpkg / "ports" / "openblas").rmdir()
        with self.assertRaisesRegex(po.PatchError, "openblas is missing"):
            po.prepare(self.vcpkg, self.av, self.out)

    def test_missing_alicevision_port_fails_through_main(self):
        (self.av / "vcpkg" / "overlay_ports" / "cctag" / "portfile.cmake").unlink()
        (self.av / "vcpkg" / "overlay_ports" / "cctag" / "vcpkg.json").unlink()
        (self.av / "vcpkg" / "overlay_ports" / "cctag").rmdir()
        argv = ["--vcpkg", str(self.vcpkg), "--alicevision-src", str(self.av), "--out", str(self.out)]
        err = io.StringIO()
        with redirect_stderr(err):
            self.assertEqual(po.main(argv), 1)
        self.assertIn("cctag is missing", err.getvalue())

    def test_own_ports_never_overlap_patched_or_alicevision_ports(self):
        own = {p.name for p in po.OWN_PORTS.iterdir() if p.is_dir()}
        self.assertFalse(own & set(po.PATCHES))
        self.assertFalse(own & set(po.ALICEVISION_PORTS))
        self.assertFalse(set(po.PATCHES) & set(po.ALICEVISION_PORTS))


if __name__ == "__main__":
    unittest.main()
