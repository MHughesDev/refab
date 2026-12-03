"""End-to-end test of assemble.py, then licences.py on its output, with synthetic PE files (P1-15)."""

from __future__ import annotations

import io
import json
import shutil
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE))

import assemble  # noqa: E402
import licences  # noqa: E402
from pe_builder import make_pe  # noqa: E402

TRIPLET = "x64-windows-refab"

SPEC = """
programs = ["aliceVision_cameraInit", "aliceVision_hardwareResources"]
data = ["share/aliceVision/cameraSensors.db"]
alicevision_notices = ["COPYING.md"]
"""


class Assemble(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        self.root = root
        self.av = root / "av"
        self.src = root / "src"
        self.cuda = root / "cuda"
        self.win = root / "win"
        self.installed = root / "installed"
        self.out = root / "pack"
        shutil.copytree(HERE / "fixtures" / "vcpkg-installed", self.installed)
        vbin = self.installed / TRIPLET / "bin"
        for d in (self.av / "bin", self.av / "share" / "aliceVision", self.src, self.cuda / "bin", self.win, vbin):
            d.mkdir(parents=True, exist_ok=True)
        self.pe(self.av / "bin" / "aliceVision_cameraInit.exe", ["ceres.dll", "KERNEL32.dll", "MSVCP140.dll"])
        self.pe(self.av / "bin" / "aliceVision_hardwareResources.exe", ["KERNEL32.dll"], ["cudart64_12.dll"])
        self.pe(self.av / "bin" / "aliceVision_notShipped.exe", ["glog.dll"])
        self.pe(vbin / "ceres.dll", ["zstd.dll", "api-ms-win-crt-heap-l1-1-0.dll"])
        self.pe(vbin / "zstd.dll", ["KERNEL32.dll"])
        self.pe(vbin / "glog.dll", ["KERNEL32.dll"])
        self.pe(self.cuda / "bin" / "cudart64_12.dll", ["KERNEL32.dll"])
        (self.cuda / "EULA.txt").write_text("NVIDIA EULA")
        (self.av / "share" / "aliceVision" / "cameraSensors.db").write_text("Canon;EOS;22.3\n")
        (self.src / "COPYING.md").write_text("MPL-2.0")
        self.spec = root / "pack.toml"
        self.spec.write_text(SPEC)

    def tearDown(self):
        self.tmp.cleanup()

    @staticmethod
    def pe(path: Path, imports, delay=()):
        path.write_bytes(make_pe(list(imports), list(delay)))

    def run_assemble(self, *extra):
        argv = [
            "--pack-spec", str(self.spec), "--alicevision", str(self.av), "--alicevision-src", str(self.src),
            "--vcpkg-installed", str(self.installed), "--triplet", TRIPLET, "--cuda", str(self.cuda),
            "--system-dir", str(self.win), "--out", str(self.out), "--meta", "alicevision=v3.3.7", *extra,
        ]
        err = io.StringIO()
        with redirect_stdout(io.StringIO()), redirect_stderr(err):
            code = assemble.main(argv)
        return code, err.getvalue()

    def test_pack_holds_exactly_the_closure_and_passes_the_licence_list(self):
        code, err = self.run_assemble()
        self.assertEqual(code, 0, err)
        files = sorted(p.relative_to(self.out).as_posix() for p in self.out.rglob("*") if p.is_file())
        self.assertEqual(
            files,
            [
                "bin/aliceVision_cameraInit.exe",
                "bin/aliceVision_hardwareResources.exe",
                "bin/ceres.dll",
                "bin/cudart64_12.dll",
                "bin/zstd.dll",
                "licenses/aliceVision/COPYING.md",
                "licenses/ceres.txt",
                "licenses/cuda/EULA.txt",
                "licenses/zstd.txt",
                "manifest.json",
                "share/aliceVision/cameraSensors.db",
            ],
        )
        manifest = json.loads((self.out / "manifest.json").read_text())
        self.assertEqual(manifest["alicevision"], "v3.3.7")
        froms = {d["file"]: d["from"] for d in manifest["dlls"]}
        self.assertEqual(froms, {"ceres.dll": "vcpkg:ceres", "zstd.dll": "vcpkg:zstd", "cudart64_12.dll": "cuda-toolkit"})
        self.assertIn("msvcp140.dll", manifest["system_dlls"])

        argv = ["--kind", "engine-pack", "--reviewed", str(HERE / "fixtures" / "reviewed.toml"), "--root", str(self.out),
                "--vcpkg-installed", str(self.installed), "--triplet", TRIPLET]
        out = io.StringIO()
        with redirect_stdout(out), redirect_stderr(out):
            self.assertEqual(licences.main(argv), 0, out.getvalue())

    def test_missing_dll_fails(self):
        (self.installed / TRIPLET / "bin" / "zstd.dll").unlink()
        code, err = self.run_assemble()
        self.assertEqual(code, 1)
        self.assertIn("zstd.dll (imported by ceres.dll)", err)

    def test_missing_program_fails(self):
        (self.av / "bin" / "aliceVision_cameraInit.exe").unlink()
        code, err = self.run_assemble()
        self.assertEqual(code, 1)
        self.assertIn("aliceVision_cameraInit", err)

    def test_python_import_fails(self):
        self.pe(self.av / "bin" / "aliceVision_cameraInit.exe", ["python313.dll"])
        code, err = self.run_assemble()
        self.assertEqual(code, 1)
        self.assertIn("imports Python", err)

    def test_missing_cuda_eula_fails(self):
        (self.cuda / "EULA.txt").unlink()
        code, err = self.run_assemble()
        self.assertEqual(code, 1)
        self.assertIn("EULA.txt is missing", err)

    def test_missing_data_fails(self):
        (self.av / "share" / "aliceVision" / "cameraSensors.db").unlink()
        code, err = self.run_assemble()
        self.assertEqual(code, 1)
        self.assertIn("cameraSensors.db", err)


if __name__ == "__main__":
    unittest.main()
