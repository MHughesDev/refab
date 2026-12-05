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

[engine]
name = "alicevision"
licences_dir = "licenses"
min_compute_capability = "5.0"
"""

# What the server (services/api/src/workers/engine.rs) and the worker
# (refab_workers/photogrammetry/engine.py) read: worker-protocol.md's shape.
ENGINE_JSON = {
    "name": "alicevision",
    "version": "3.3.7",
    "build": "refab",
    "build_id": "https://ci.example/runs/1",
    "programs_dir": "bin",
    "pipelines": {"full": {"tiers": ["cuda"]}, "draft": {"tiers": ["cpu"]}},
    "cuda": {"min_compute_capability": "5.0", "min_driver_cuda": "12.9"},
    "licences_dir": "licenses",
}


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
            "--system-dir", str(self.win), "--out", str(self.out), "--meta", "alicevision=v3.3.7",
            "--meta", "cuda=12.9.1", "--meta", "built_by=https://ci.example/runs/1", *extra,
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
                "engine.json",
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

    def test_engine_json_written_and_read_the_same(self):
        """The pack's engine.json is exactly worker-protocol.md's manifest, the
        fields the server's and the worker's readers take (the server's test
        engine_json_written_and_read_the_same reads it with both)."""
        code, err = self.run_assemble()
        self.assertEqual(code, 0, err)
        engine = json.loads((self.out / "engine.json").read_text())
        self.assertEqual(engine, ENGINE_JSON)
        self.assertTrue((self.out / engine["programs_dir"]).is_dir())
        self.assertTrue((self.out / engine["licences_dir"]).is_dir())
        # engine-json alone writes the same file.
        only = Path(self.tmp.name) / "only"
        argv = ["engine-json", "--pack-spec", str(self.spec), "--out", str(only), "--meta", "alicevision=v3.3.7",
                "--meta", "cuda=12.9.1", "--meta", "built_by=https://ci.example/runs/1"]
        self.assertEqual(assemble.main(argv), 0)
        self.assertEqual((only / "engine.json").read_bytes(), (self.out / "engine.json").read_bytes())

    def test_engine_json_without_cuda_has_only_the_draft_pipeline(self):
        spec = assemble.load_spec(self.spec)
        engine = assemble.engine_manifest(spec, {"alicevision": "v3.3.7"})
        self.assertEqual(engine["pipelines"], {"draft": {"tiers": ["cpu"]}})
        self.assertNotIn("cuda", engine)
        self.assertEqual(engine["build_id"], "local")
        with self.assertRaisesRegex(ValueError, "vX.Y.Z"):
            assemble.engine_manifest(spec, {"alicevision": "develop"})

    def test_cuda_dll_without_cuda_meta_fails(self):
        code, err = self.run_assemble_meta(["alicevision=v3.3.7"])
        self.assertEqual(code, 1)
        self.assertIn("CUDA DLL ships exactly when", err)

    def run_assemble_meta(self, meta):
        argv = [
            "--pack-spec", str(self.spec), "--alicevision", str(self.av), "--alicevision-src", str(self.src),
            "--vcpkg-installed", str(self.installed), "--triplet", TRIPLET, "--cuda", str(self.cuda),
            "--system-dir", str(self.win), "--out", str(self.out),
        ]
        for m in meta:
            argv += ["--meta", m]
        err = io.StringIO()
        with redirect_stdout(io.StringIO()), redirect_stderr(err):
            code = assemble.main(argv)
        return code, err.getvalue()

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
