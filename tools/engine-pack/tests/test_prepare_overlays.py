"""Unit tests of prepare_overlays.py against fake vcpkg and AliceVision checkouts (P1-15)."""

from __future__ import annotations

import hashlib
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


KUBAZIP = """vcpkg_from_github(
    REPO kuba--/zip
    REF "v${VERSION}"
    SHA512 4686b2b7e626fc68e8715559b08981823e43141f61a3814d5075dc5257c51056d2259e5358ad8477e2a73c7d4b43c6bdc2cb11111d10c86ba4d832b6bccb330d
)
"""


LIBLEMON = """set(VERSION ed2c21cbd6ef)

""" + po.LIBLEMON_DOWNLOAD + """

vcpkg_extract_source_archive(SOURCE_PATH ARCHIVE "${ARCHIVE}")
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
        self.port(self.vcpkg / "ports" / "kubazip", KUBAZIP)
        for name in po.ALICEVISION_PORTS:
            self.port(self.av / "vcpkg" / "overlay_ports" / name, LIBLEMON if name == "liblemon" else f"# {name}\n")
        self.lemon = root / "lemon-ed2c21cbd6ef.zip"
        self.lemon.write_bytes(b"PK fake archive")
        self.lemon_sha = hashlib.sha512(self.lemon.read_bytes()).hexdigest()

    def prepare(self):
        return po.prepare(self.vcpkg, self.av, self.out, self.lemon, self.lemon_sha)

    def tearDown(self):
        self.tmp.cleanup()

    def port(self, folder: Path, portfile: str):
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "portfile.cmake").write_text(portfile)
        (folder / "vcpkg.json").write_text("{}")

    def test_makes_every_overlay_with_the_patches(self):
        made = self.prepare()
        self.assertIn("lapack: Refab", made)
        self.assertIn("openblas: vcpkg, patched", made)
        self.assertIn("geogram: vcpkg, patched", made)
        self.assertIn("kubazip: vcpkg, patched", made)
        for name in po.ALICEVISION_PORTS:
            self.assertIn(f"{name}: AliceVision, local archive" if name == "liblemon" else f"{name}: AliceVision", made)
        openblas = (self.out / "openblas" / "portfile.cmake").read_text()
        self.assertIn("-DBUILD_WITHOUT_LAPACK=OFF", openblas)
        self.assertIn("-DC_LAPACK=ON", openblas)
        self.assertNotIn("-DBUILD_WITHOUT_LAPACK=ON", openblas)
        self.assertIn("lapack-netlib/LICENSE", openblas)
        geogram = (self.out / "geogram" / "portfile.cmake").read_text()
        for flag in ("TETGEN", "TRIANGLE", "HLBFGS", "LUA"):
            self.assertIn(f"-DGEOGRAM_WITH_{flag}=OFF", geogram)
        # PoissonRecon's <hash_map> is replaced before configuring.
        self.assertLess(geogram.index("PoissonRecon/Hash.h"), geogram.index("vcpkg_cmake_configure("))
        self.assertIn("using hash_map = std::unordered_map", geogram)
        self.assertTrue((self.out / "lapack" / "vcpkg-cmake-wrapper.cmake").is_file())
        # the checkouts themselves are untouched
        self.assertEqual((self.vcpkg / "ports" / "openblas" / "portfile.cmake").read_text(), OPENBLAS)

    def test_rerun_replaces_the_output(self):
        self.prepare()
        (self.out / "stale").mkdir()
        self.prepare()
        self.assertFalse((self.out / "stale").exists())

    def test_patch_text_missing_fails(self):
        (self.vcpkg / "ports" / "geogram" / "portfile.cmake").write_text("vcpkg_cmake_configure()\n")
        with self.assertRaisesRegex(po.PatchError, "geogram/portfile.cmake: expected .* found it 0 times"):
            self.prepare()

    def test_patch_text_twice_fails(self):
        (self.vcpkg / "ports" / "geogram" / "portfile.cmake").write_text(GEOGRAM + GEOGRAM)
        with self.assertRaisesRegex(po.PatchError, "found it 2 times"):
            self.prepare()

    def test_missing_upstream_port_fails(self):
        (self.vcpkg / "ports" / "openblas" / "portfile.cmake").unlink()
        (self.vcpkg / "ports" / "openblas" / "vcpkg.json").unlink()
        (self.vcpkg / "ports" / "openblas").rmdir()
        with self.assertRaisesRegex(po.PatchError, "openblas is missing"):
            self.prepare()

    def test_missing_alicevision_port_fails_through_main(self):
        (self.av / "vcpkg" / "overlay_ports" / "cctag" / "portfile.cmake").unlink()
        (self.av / "vcpkg" / "overlay_ports" / "cctag" / "vcpkg.json").unlink()
        (self.av / "vcpkg" / "overlay_ports" / "cctag").rmdir()
        argv = ["--vcpkg", str(self.vcpkg), "--alicevision-src", str(self.av), "--out", str(self.out),
                "--liblemon-archive", str(self.lemon), "--liblemon-sha512", self.lemon_sha]
        err = io.StringIO()
        with redirect_stderr(err):
            self.assertEqual(po.main(argv), 1)
        self.assertIn("cctag is missing", err.getvalue())

    def test_own_ports_never_overlap_patched_or_alicevision_ports(self):
        own = {p.name for p in po.OWN_PORTS.iterdir() if p.is_dir()}
        self.assertFalse(own & set(po.PATCHES))
        self.assertFalse(own & set(po.ALICEVISION_PORTS))
        self.assertFalse(set(po.PATCHES) & set(po.ALICEVISION_PORTS))


    def test_kubazip_is_fetched_by_commit_not_by_the_moved_tag(self):
        self.prepare()
        kubazip = (self.out / "kubazip" / "portfile.cmake").read_text()
        self.assertIn("REF 02f1934838db8de56aaf78f13080981fbd564d2b", kubazip)
        self.assertNotIn('REF "v${VERSION}"', kubazip)
        self.assertNotIn("4686b2b7e626", kubazip)

    def test_liblemon_takes_the_local_archive_checked_by_sha512(self):
        self.prepare()
        port = (self.out / "liblemon" / "portfile.cmake").read_text()
        self.assertNotIn("lemon.cs.elte.hu", port)
        self.assertNotIn("029640e4f791", port)
        self.assertNotIn("SKIP_SHA512", port)
        self.assertIn(f'set(ARCHIVE "{self.lemon.as_posix()}")', port)
        self.assertIn(f'STREQUAL "{self.lemon_sha}"', port)
        self.assertLess(port.index("FATAL_ERROR"), port.index("vcpkg_extract_source_archive"))

    def test_liblemon_archive_with_another_sha512_fails(self):
        with self.assertRaisesRegex(po.PatchError, "does not have the SHA512 given"):
            po.prepare(self.vcpkg, self.av, self.out, self.lemon, "0" * 128)
        with self.assertRaisesRegex(po.PatchError, "128 hex digits"):
            po.prepare(self.vcpkg, self.av, self.out, self.lemon, "abc")
        with self.assertRaisesRegex(po.PatchError, "absolute path"):
            po.prepare(self.vcpkg, self.av, self.out, Path("lemon.zip"), self.lemon_sha)

    def test_liblemon_port_whose_download_moved_fails(self):
        (self.av / "vcpkg" / "overlay_ports" / "liblemon" / "portfile.cmake").write_text("# changed upstream\n")
        with self.assertRaisesRegex(po.PatchError, "liblemon/portfile.cmake: expected .* found it 0 times"):
            self.prepare()


if __name__ == "__main__":
    unittest.main()
