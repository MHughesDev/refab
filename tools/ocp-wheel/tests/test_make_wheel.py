"""Unit tests of make_wheel.py (stage, tree, pack) and check_import.py's verdicts, on Linux (P1-15)."""

from __future__ import annotations

import base64
import csv
import hashlib
import io
import json
import sys
import tempfile
import types
import unittest
import zipfile
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

HERE = Path(__file__).resolve().parent
TOOLS = HERE.parent.parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(TOOLS / "engine-pack"))
sys.path.insert(0, str(TOOLS / "engine-pack" / "tests"))

import check_import  # noqa: E402
import licences  # noqa: E402
import make_wheel  # noqa: E402
from pe_builder import make_pe  # noqa: E402

TRIPLET = "x64-windows-refab"
OCCT = ["TKernel.dll", "TKMath.dll", "TKService.dll"]


def quiet(fn, *args):
    out = io.StringIO()
    with redirect_stdout(out), redirect_stderr(out):
        code = fn(*args)
    return code, out.getvalue()


class Stage(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        self.root = root
        self.occt = root / "occt-install" / "bin"
        self.installed = root / "installed"
        vbin = self.installed / TRIPLET / "bin"
        info = self.installed / "vcpkg" / "info"
        for d in (self.occt, vbin, info, self.installed / TRIPLET / "share" / "freetype"):
            d.mkdir(parents=True)
        (info / f"freetype_2.13.3_{TRIPLET}.list").write_text(f"{TRIPLET}/bin/freetype.dll\n{TRIPLET}/share/freetype/copyright\n")
        (info / f"fmt_12.1.0_{TRIPLET}.list").write_text(f"{TRIPLET}/include/fmt/core.h\n{TRIPLET}/share/fmt/copyright\n")
        (self.installed / TRIPLET / "share" / "freetype" / "copyright").write_text(
            "The FreeType Project LICENSE ... or the GNU General Public License (GPL), version 2\n"
        )
        (self.installed / TRIPLET / "share" / "fmt").mkdir()
        (self.installed / TRIPLET / "share" / "fmt" / "copyright").write_text("MIT\n")
        self.pe(self.occt / "TKernel.dll", ["KERNEL32.dll", "MSVCP140.dll"])
        self.pe(self.occt / "TKMath.dll", ["TKernel.dll"])
        self.pe(self.occt / "TKService.dll", ["TKMath.dll", "freetype.dll", "WINMM.dll"])
        self.pe(self.occt / "TKUnused.dll", ["TKernel.dll"])
        self.pe(vbin / "freetype.dll", ["KERNEL32.dll"])
        self.pyd = root / "build" / "OCP.cp313-win_amd64.pyd"
        self.pyd.parent.mkdir()
        self.pe(self.pyd, ["TKService.dll", "TKernel.dll", "python313.dll", "VCRUNTIME140.dll"])
        self.lgpl = root / "LICENSE_LGPL_21.txt"
        self.lgpl.write_text("GNU LESSER GENERAL PUBLIC LICENSE")
        self.stage_dir = root / "stage"

    def tearDown(self):
        self.tmp.cleanup()

    @staticmethod
    def pe(path, imports):
        path.write_bytes(make_pe(imports))

    def run_stage(self):
        return quiet(
            make_wheel.main,
            [
                "stage", "--pyd", str(self.pyd), "--occt-bin", str(self.occt), "--vcpkg-installed", str(self.installed),
                "--triplet", TRIPLET, "--notice", f"OCCT/LICENSE_LGPL_21.txt={self.lgpl}",
                "--notice", f"fmt.txt={self.installed / TRIPLET / 'share' / 'fmt' / 'copyright'}",
                "--occt-version", "8.0.1", "--occt-tag", "V8_0_1", "--occt-commit", "b8f597c677811d1f9f4d8a97f5ae2825c0353a42",
                "--ocp-version", "8.0.1.1", "--out", str(self.stage_dir),
            ],
        )

    def files(self):
        return sorted(p.relative_to(self.stage_dir).as_posix() for p in self.stage_dir.rglob("*") if p.is_file())

    def test_stage_layout_real_names_and_licence_list(self):
        code, out = self.run_stage()
        self.assertEqual(code, 0, out)
        self.assertEqual(
            self.files(),
            [
                "OCP/OCP.cp313-win_amd64.pyd",
                "OCP/__init__.py",
                "OCP/libs/freetype.dll",
                "OCP/licenses/OCCT/LICENSE_LGPL_21.txt",
                "OCP/licenses/README.txt",
                "OCP/licenses/fmt.txt",
                "OCP/licenses/freetype.txt",
                "OCP/occt/TKMath.dll",
                "OCP/occt/TKService.dll",
                "OCP/occt/TKernel.dll",
            ],
        )
        readme = (self.stage_dir / "OCP" / "licenses" / "README.txt").read_text()
        self.assertIn("Open CASCADE Technology 8.0.1", readme)
        self.assertIn("tag V8_0_1 (commit b8f597c677811d1f9f4d8a97f5ae2825c0353a42)", readme)
        # Where the exact source is (ADR-0043), and no file the wheel lacks.
        self.assertIn("occt-8.0.1-source.tar.gz: a file on each Refab release", readme)
        self.assertNotIn("on request", readme)
        self.assertNotIn("licences.md lists", readme)
        init = (self.stage_dir / "OCP" / "__init__.py").read_text()
        self.assertIn('("occt", "libs")', init)
        self.assertIn("from OCP.OCP import *", init)
        compile(init, "OCP/__init__.py", "exec")

        argv = ["--kind", "ocp-wheel", "--reviewed", str(HERE.parent / "reviewed-licences.toml"), "--root", str(self.stage_dir),
                "--notices", "OCP/licenses", "--vcpkg-installed", str(self.installed), "--triplet", TRIPLET,
                "--json", str(self.root / "l.json")]
        code, out = quiet(licences.main, argv)
        self.assertEqual(code, 0, out)
        rows = {r["path"]: r["licence"] for r in json.loads((self.root / "l.json").read_text())["files"]}
        self.assertEqual(rows["OCP/occt/TKernel.dll"], "LGPL-2.1-only WITH OCCT-exception-1.0")
        self.assertEqual(rows["OCP/libs/freetype.dll"], "FTL OR GPL-2.0-or-later")

    def test_freeimage_import_is_caught(self):
        self.pe(self.occt / "TKService.dll", ["TKMath.dll", "freetype.dll", "FreeImage.dll"])
        self.pe(self.occt / "FreeImage.dll", ["KERNEL32.dll"])
        code, out = self.run_stage()
        self.assertEqual(code, 0, out)
        self.assertIn("OCP/libs/FreeImage.dll", self.files())
        argv = ["--kind", "ocp-wheel", "--reviewed", str(HERE.parent / "reviewed-licences.toml"), "--root", str(self.stage_dir),
                "--notices", "OCP/licenses", "--vcpkg-installed", str(self.installed), "--triplet", TRIPLET]
        code, out = quiet(licences.main, argv)
        self.assertEqual(code, 1)
        self.assertIn("OCP/libs/FreeImage.dll: no vcpkg port and no [[file]] rule: unknown licence", out)

    def test_missing_dll_fails(self):
        (self.installed / TRIPLET / "bin" / "freetype.dll").unlink()
        code, out = self.run_stage()
        self.assertEqual(code, 1)
        self.assertIn("freetype.dll (imported by TKService.dll)", out)

    def test_other_python_fails(self):
        self.pe(self.pyd, ["TKernel.dll", "python312.dll"])
        code, out = self.run_stage()
        self.assertEqual(code, 1)
        self.assertIn("python312.dll", out)


class Tree(unittest.TestCase):
    def test_writes_one_package_per_binding_module(self):
        ocp = types.ModuleType("OCP")
        gp = types.ModuleType("OCP.gp")
        geom = types.ModuleType("OCP.Geom")
        nested = types.ModuleType("OCP.Geom.GeomEval_RepCurveDesc")
        geom.GeomEval_RepCurveDesc = nested
        ocp.gp, ocp.Geom = gp, geom
        ocp.os = types.ModuleType("os")  # not a binding module: skipped
        with tempfile.TemporaryDirectory() as tmp:
            dest = Path(tmp)
            written = make_wheel.write_tree(ocp, dest)
            self.assertEqual(len(written), 3)
            self.assertEqual((dest / "gp" / "__init__.py").read_text(), "from ..OCP.gp import *\n")
            self.assertEqual(
                (dest / "Geom" / "GeomEval_RepCurveDesc" / "__init__.py").read_text(),
                "from ..OCP.Geom.GeomEval_RepCurveDesc import *\n",
            )
            self.assertFalse((dest / "os").exists())


class Pack(unittest.TestCase):
    def test_wheel_metadata_and_record(self):
        with tempfile.TemporaryDirectory() as tmp:
            st = Path(tmp) / "stage"
            (st / "OCP" / "occt").mkdir(parents=True)
            (st / "OCP" / "__init__.py").write_text("from OCP.OCP import *\n")
            (st / "OCP" / "occt" / "TKernel.dll").write_bytes(b"MZ fake")
            code, out = quiet(make_wheel.main, ["pack", "--stage", str(st), "--version", "8.0.1.1.0+refab.1", "--out", str(Path(tmp) / "dist")])
            self.assertEqual(code, 0, out)
            wheel = Path(tmp) / "dist" / "cadquery_ocp_novtk-8.0.1.1.0+refab.1-cp313-cp313-win_amd64.whl"
            with zipfile.ZipFile(wheel) as z:
                info = "cadquery_ocp_novtk-8.0.1.1.0+refab.1.dist-info"
                names = set(z.namelist())
                self.assertIn("OCP/occt/TKernel.dll", names)
                meta = z.read(f"{info}/METADATA").decode()
                self.assertIn("Name: cadquery-ocp-novtk", meta)
                self.assertIn("Requires-Python: >=3.13,<3.14", meta)
                self.assertIn("Root-Is-Purelib: false", z.read(f"{info}/WHEEL").decode())
                self.assertIn("Tag: cp313-cp313-win_amd64", z.read(f"{info}/WHEEL").decode())
                rows = list(csv.reader(io.StringIO(z.read(f"{info}/RECORD").decode())))
                self.assertEqual({r[0] for r in rows}, names)
                for arc, digest, size in rows:
                    if arc.endswith("RECORD"):
                        self.assertEqual((digest, size), ("", ""))
                        continue
                    data = z.read(arc)
                    expect = base64.urlsafe_b64encode(hashlib.sha256(data).digest()).rstrip(b"=").decode()
                    self.assertEqual(digest, f"sha256={expect}")
                    self.assertEqual(int(size), len(data))


class CheckImport(unittest.TestCase):
    PKG = Path("C:/py/Lib/site-packages/OCP")

    def paths(self, *extra):
        occt = [str(self.PKG / "occt" / n) for n in OCCT]
        return ["C:/py/python.exe", "C:/Windows/System32/KERNEL32.DLL", str(self.PKG / "OCP.cp313-win_amd64.pyd"), *occt, *extra]

    def test_clean_process_passes(self):
        self.assertEqual(check_import.problems(self.paths(str(self.PKG / "libs" / "freetype.dll")), self.PKG), [])

    def test_freeimage_and_libraw_fail(self):
        bad = check_import.problems(self.paths("C:/x/FreeImage.dll", "C:/x/raw-4406ceb5.dll", "C:/x/libraw_r.dll"), self.PKG)
        self.assertEqual(len(bad), 3, bad)

    def test_mangled_names_fail(self):
        bad = check_import.problems(self.paths("C:/x/TKBO-ba3dfa31c397ee15234ce71c83abe755.dll"), self.PKG)
        self.assertTrue(any("mangled" in b for b in bad), bad)
        self.assertTrue(any("outside OCP/occt" in b for b in bad), bad)

    def test_tkernel_must_load_from_the_package(self):
        bad = check_import.problems(["C:/py/python.exe", "C:/other/TKernel.dll"], self.PKG)
        self.assertEqual(bad, ["OCCT DLL loaded from outside OCP/occt: C:/other/TKernel.dll"])
        self.assertEqual(check_import.problems(["C:/py/python.exe"], self.PKG), ["TKernel.dll is not loaded under its real name"])


if __name__ == "__main__":
    unittest.main()
