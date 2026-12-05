"""Unit tests of licences.py, the engine pack's and the OCP wheel's licence list (P1-15).

Run: python3 -m unittest discover -s tools/engine-pack/tests (or `just engine-pack-selftest`).
"""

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

import licences  # noqa: E402
from pe_builder import make_pe  # noqa: E402

FIXTURES = HERE / "fixtures"
INSTALLED = FIXTURES / "vcpkg-installed"
REVIEWED = FIXTURES / "reviewed.toml"
TRIPLET = "x64-windows-refab"
PERMISSIVE = licences.read_permissive()


def allowed(text, kind="engine-pack", path="bin/x.dll"):
    return licences.licence_allowed(text, kind, path, PERMISSIVE)[0]


class LicenceExpressions(unittest.TestCase):
    def test_permissive_and_adr_0034_licences_pass(self):
        for lid in ("MIT", "BSD-3-Clause", "Apache-2.0", "MPL-2.0", "BSL-1.0", "IJG", "libpng-2.0", "libtiff",
                    "bzip2-1.0.6", "0BSD", "FTL", "MIT-CMU", "EPL-1.0", "Zlib"):
            self.assertTrue(allowed(lid), lid)

    def test_gpl_fails(self):
        for lid in ("GPL-2.0-only", "GPL-2.0-or-later", "GPL-3.0-only", "gpl-3.0-or-later"):
            self.assertFalse(allowed(lid), lid)

    def test_lgpl_fails(self):
        for lid in ("LGPL-2.1-only", "LGPL-2.1-or-later", "LGPL-3.0-only"):
            self.assertFalse(allowed(lid), lid)

    def test_agpl_fails(self):
        self.assertFalse(allowed("AGPL-3.0-only"))
        self.assertFalse(allowed("MIT AND AGPL-3.0-or-later"))

    def test_unknown_fails(self):
        for text in ("UNKNOWN", "Proprietary", "CC-BY-NC-4.0", "LicenseRef-Something", "Apache 2.0", ""):
            self.assertFalse(allowed(text), text)

    def test_dual_licence_passes_on_its_allowed_side(self):
        self.assertTrue(allowed("BSD-3-Clause OR GPL-2.0-only"))
        self.assertTrue(allowed("(GPL-2.0-only OR FTL) AND Zlib"))
        self.assertFalse(allowed("BSD-3-Clause AND GPL-2.0-only"))

    def test_gcc_runtime_exception_is_not_allowed_in_the_engine_pack(self):
        # ADR-0034 allows it only inside NumPy and SciPy.
        self.assertFalse(allowed("GPL-3.0-or-later WITH GCC-exception-3.1"))

    def test_exception_on_an_allowed_licence_passes(self):
        self.assertTrue(allowed("Apache-2.0 WITH LLVM-exception"))

    def test_cuda_eula_only_for_attachment_a_files_in_the_engine_pack(self):
        lic = "LicenseRef-NVIDIA-CUDA-EULA"
        self.assertTrue(allowed(lic, path="bin/cudart64_12.dll"))
        self.assertTrue(allowed(lic, path="bin/cublasLt64_12.dll"))
        self.assertTrue(allowed(lic, path="bin/nppc64_12.dll"))
        self.assertFalse(allowed(lic, path="bin/cudnn64_9.dll"))  # cuDNN is not in Attachment A
        self.assertFalse(allowed(lic, path="bin/nvJitLink_120_0.dll"))
        self.assertFalse(allowed(lic, kind="ocp-wheel", path="bin/cudart64_12.dll"))
        self.assertFalse(allowed(lic, path=None))  # never for a whole vcpkg port

    def test_occt_lgpl_only_for_occt_dlls_in_their_own_folder(self):
        occt = "LGPL-2.1-only WITH OCCT-exception-1.0"
        self.assertTrue(allowed(occt, kind="ocp-wheel", path="OCP/occt/TKernel.dll"))
        self.assertFalse(allowed(occt, kind="ocp-wheel", path="OCP/libs/TKernel.dll"))
        self.assertFalse(allowed(occt, kind="ocp-wheel", path="OCP/occt/FreeImage.dll"))
        self.assertFalse(allowed(occt, kind="engine-pack", path="OCP/occt/TKernel.dll"))
        self.assertFalse(allowed("LGPL-2.1-only", kind="ocp-wheel", path="OCP/occt/TKernel.dll"))

    def test_bad_expressions_fail_with_a_reason(self):
        for text in ("MIT AND", "(MIT", "MIT)", "AND MIT", "MIT WITH"):
            ok, why = licences.licence_allowed(text, "engine-pack", "bin/x.dll", PERMISSIVE)
            self.assertFalse(ok, text)
            self.assertTrue(why, text)


class Pack:
    """A throwaway pack folder and a copy of the fixture vcpkg tree."""

    def __init__(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.root = self.tmp / "pack"
        self.installed = self.tmp / "installed"
        shutil.copytree(INSTALLED, self.installed)
        (self.root / "bin").mkdir(parents=True)
        (self.root / "licenses").mkdir()

    def add(self, rel, data=None, notice_for=None):
        path = self.root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(make_pe(["KERNEL32.dll"]) if data is None else data)
        if notice_for:
            (self.root / "licenses" / f"{notice_for}.txt").write_text("notice")
        return path

    def check(self, kind="engine-pack", reviewed=REVIEWED, installed=True, extra=()):
        out = io.StringIO()
        md = self.tmp / "licences.md"
        js = self.tmp / "licences.json"
        argv = ["--kind", kind, "--reviewed", str(reviewed), "--root", str(self.root), "--out", str(md), "--json", str(js)]
        if installed:
            argv += ["--vcpkg-installed", str(self.installed), "--triplet", TRIPLET]
        argv += list(extra)
        with redirect_stdout(out), redirect_stderr(out):
            code = licences.main(argv)
        return code, json.loads(js.read_text()), md.read_text()

    def close(self):
        shutil.rmtree(self.tmp)


class LicenceList(unittest.TestCase):
    def setUp(self):
        self.pack = Pack()

    def tearDown(self):
        self.pack.close()

    def problems(self, **kw):
        code, data, _md = self.pack.check(**kw)
        return code, data["problems"]

    def test_clean_pack_passes_and_lists_every_dll_with_its_licence(self):
        self.pack.add("bin/aliceVision_cameraInit.exe")
        self.pack.add("bin/ceres.dll", notice_for="ceres")
        self.pack.add("bin/zstd.dll", notice_for="zstd")
        self.pack.add("bin/cudart64_12.dll")
        self.pack.add("share/aliceVision/cameraSensors.db", b"db")
        code, data, md = self.pack.check()
        self.assertEqual(code, 0, data["problems"])
        rows = {r["path"]: r for r in data["files"]}
        self.assertEqual(rows["bin/ceres.dll"]["licence"], "BSD-3-Clause")
        self.assertEqual(rows["bin/ceres.dll"]["source"], "vcpkg: ceres 2.2.0")
        self.assertEqual(rows["bin/zstd.dll"]["licence"], "BSD-3-Clause OR GPL-2.0-only")
        self.assertEqual(rows["bin/cudart64_12.dll"]["licence"], "LicenseRef-NVIDIA-CUDA-EULA")
        self.assertEqual(rows["bin/aliceVision_cameraInit.exe"]["licence"], "MPL-2.0 AND MIT")
        self.assertNotIn("licenses/ceres.txt", rows)  # notices are not themselves listed
        self.assertIn("| `bin/ceres.dll` | vcpkg: ceres 2.2.0 | BSD-3-Clause |", md)
        self.assertIn("OK: every file has an allowed licence", md)

    def test_licence_list_fails_on_gpl(self):
        self.pack.add("bin/gpl-thing.dll")
        code, problems = self.problems()
        self.assertEqual(code, 1)
        self.assertTrue(any("bin/gpl-thing.dll" in p and "GPL-2.0-or-later" in p for p in problems), problems)

    def test_licence_list_fails_on_lgpl(self):
        self.pack.add("bin/lgpl.dll")
        code, problems = self.problems()
        self.assertEqual(code, 1)
        self.assertTrue(any("bin/lgpl.dll" in p for p in problems), problems)

    def test_licence_list_fails_on_agpl(self):
        self.pack.add("bin/agpl.dll")
        code, problems = self.problems()
        self.assertEqual(code, 1)
        self.assertTrue(any("bin/agpl.dll" in p for p in problems), problems)

    def test_licence_list_fails_on_unknown(self):
        self.pack.add("bin/mystery.dll")
        code, problems = self.problems()
        self.assertEqual(code, 1)
        self.assertTrue(any("bin/mystery.dll" in p and "unknown licence" in p for p in problems), problems)

    def test_unknown_data_file_fails_too(self):
        self.pack.add("share/aliceVision/vlfeat_K80L3.SIFT.tree", b"tree")
        code, problems = self.problems()
        self.assertEqual(code, 1)
        self.assertTrue(any("vlfeat_K80L3.SIFT.tree" in p for p in problems), problems)

    def test_gcc_runtime_fails_in_the_engine_pack(self):
        self.pack.add("bin/gcc-runtime.dll")
        self.assertEqual(self.problems()[0], 1)

    def test_dual_and_epl_pass(self):
        self.pack.add("bin/dual.dll")
        self.pack.add("bin/epl.dll")
        code, problems = self.problems()
        self.assertEqual(code, 0, problems)

    def test_cuda_dll_outside_attachment_a_fails(self):
        self.pack.add("bin/cudnn64_9.dll")
        code, problems = self.problems()
        self.assertEqual(code, 1)
        self.assertTrue(any("cudnn64_9.dll" in p for p in problems), problems)

    def test_marker_of_a_forbidden_library_fails(self):
        self.pack.add("bin/ceres.dll", make_pe(["KERNEL32.dll"], extra=b"cholmod_super_numeric\0"), notice_for="ceres")
        code, problems = self.problems()
        self.assertEqual(code, 1)
        self.assertTrue(any("cholmod_" in p and "CHOLMOD" in p for p in problems), problems)

    def test_reviewed_marker_exception_passes(self):
        self.pack.add("bin/geogram.dll", make_pe(["KERNEL32.dll"], extra=b"cholmod_start\0"))
        code, problems = self.problems()
        self.assertFalse(any("geogram.dll" in p for p in problems), problems)

    def test_marker_exception_fails_when_the_library_is_imported(self):
        self.pack.add("bin/geogram.dll", make_pe(["KERNEL32.dll", "libcholmod.dll"], extra=b"cholmod_start\0"))
        code, problems = self.problems()
        self.assertEqual(code, 1)
        self.assertTrue(any("geogram.dll" in p and "imports libcholmod.dll" in p for p in problems), problems)

    def test_marker_exception_covers_only_its_file(self):
        self.pack.add("bin/other.dll", make_pe(["KERNEL32.dll"], extra=b"cholmod_start\0"))
        code, problems = self.problems()
        self.assertEqual(code, 1)
        self.assertTrue(any("other.dll" in p and "cholmod_" in p for p in problems), problems)

    def test_missing_notice_fails(self):
        self.pack.add("bin/glog.dll")  # no licenses/glog.txt
        code, problems = self.problems()
        self.assertEqual(code, 1)
        self.assertTrue(any("licenses/glog.txt" in p for p in problems), problems)

    def test_unreviewed_port_fails(self):
        info = self.pack.installed / "vcpkg" / "info"
        (info / f"suitesparse-cholmod_7.8.3_{TRIPLET}.list").write_text(f"{TRIPLET}/bin/cholmod.dll\n")
        code, problems = self.problems()
        self.assertEqual(code, 1)
        self.assertTrue(any("suitesparse-cholmod" in p and "not in the reviewed list" in p for p in problems), problems)

    def test_ports_of_other_triplets_are_ignored(self):
        code, data, _ = self.pack.check()
        self.assertNotIn("other", [r["path"] for r in data["ports"]])
        self.assertEqual(code, 0, data["problems"])

    def test_copyleft_text_without_a_note_fails(self):
        reviewed = self.pack.tmp / "reviewed.toml"
        reviewed.write_text(REVIEWED.read_text().replace(', copyleft_note = "dual licence; we take BSD"', ""))
        code, problems = self.problems(reviewed=reviewed)
        self.assertEqual(code, 1)
        self.assertTrue(any("zstd" in p and "copyleft_note" in p for p in problems), problems)

    def test_metaport_with_binaries_fails(self):
        info = self.pack.installed / "vcpkg" / "info" / f"lapack_2023-06-10_{TRIPLET}.list"
        info.write_text(info.read_text() + f"{TRIPLET}/bin/liblapack.dll\n")
        code, problems = self.problems()
        self.assertEqual(code, 1)
        self.assertTrue(any("lapack" in p and "metaport" in p for p in problems), problems)

    def test_port_with_a_forbidden_licence_fails(self):
        reviewed = self.pack.tmp / "reviewed.toml"
        reviewed.write_text(REVIEWED.read_text().replace('glog = { licence = "BSD-3-Clause" }', 'glog = { licence = "LGPL-2.1-or-later" }'))
        code, problems = self.problems(reviewed=reviewed)
        self.assertEqual(code, 1)
        self.assertTrue(any(p.startswith("port glog") for p in problems), problems)

    def test_notices_folder_can_move(self):
        self.pack.add("OCP/libs/ceres.dll")
        (self.pack.root / "OCP" / "licenses").mkdir(parents=True)
        (self.pack.root / "OCP" / "licenses" / "OCCT.txt").write_text("LGPL-2.1 and the OCCT exception")
        code, problems = self.problems(kind="ocp-wheel", extra=["--notices", "OCP/licenses"])
        self.assertEqual(code, 1)
        self.assertEqual(problems, ["OCP/licenses/ceres.txt: the notice of ceres, which ships, is missing"])
        (self.pack.root / "OCP" / "licenses" / "ceres.txt").write_text("BSD")
        self.assertEqual(self.problems(kind="ocp-wheel", extra=["--notices", "OCP/licenses"]), (0, []))

    def test_ocp_wheel_occt_dlls_pass_only_in_their_folder(self):
        self.pack.add("OCP/occt/TKernel.dll")
        self.pack.add("OCP/libs/TKfake.dll")
        code, problems = self.problems(kind="ocp-wheel", installed=False)
        self.assertEqual(code, 1)
        self.assertEqual([p for p in problems if "TKernel" in p], [])
        self.assertTrue(any("OCP/libs/TKfake.dll" in p for p in problems), problems)


class RealReviewedList(unittest.TestCase):
    """The committed lists (tools/<kind>/reviewed-licences.toml) load and name only allowed licences."""

    def test_committed_reviewed_lists(self):
        tools = HERE.parent.parent
        found = 0
        for kind in licences.RESTRICTED:
            path = tools / kind / "reviewed-licences.toml"
            if not path.is_file():
                continue
            found += 1
            reviewed = licences.load_reviewed(path)
            for name, entry in reviewed.ports.items():
                if entry["licence"] == "none":
                    continue
                ok, why = licences.licence_allowed(entry["licence"], kind, None, PERMISSIVE)
                self.assertTrue(ok, f"{path}: port {name}: {entry['licence']} {why}")
            for rule in reviewed.files:
                licences.evaluate(rule.licence, lambda _id, _exc: True)  # parses
        self.assertGreaterEqual(found, 1)


if __name__ == "__main__":
    unittest.main()
