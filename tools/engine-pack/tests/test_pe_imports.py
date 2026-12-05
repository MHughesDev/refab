"""Unit tests of pe_imports.py on synthetic PE files (P1-15)."""

from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE))

import pe_imports  # noqa: E402
from pe_builder import make_pe  # noqa: E402


class Imports(unittest.TestCase):
    def test_pe32_plus_imports_then_delay_imports(self):
        data = make_pe(["KERNEL32.dll", "ceres.dll"], ["cudart64_12.dll"])
        self.assertEqual(pe_imports.imports(data), ["KERNEL32.dll", "ceres.dll", "cudart64_12.dll"])

    def test_pe32(self):
        data = make_pe(["a.dll"], ["b.dll"], pe32=True)
        self.assertEqual(pe_imports.imports(data), ["a.dll", "b.dll"])

    def test_old_style_delay_import_uses_virtual_addresses(self):
        # Old-style (VA) delay-import descriptors exist only in 32-bit images.
        self.assertEqual(pe_imports.imports(make_pe([], ["late.dll"], pe32=True, old_style_delay=True)), ["late.dll"])

    def test_no_imports(self):
        self.assertEqual(pe_imports.imports(make_pe()), [])

    def test_not_a_pe_file(self):
        for data in (b"", b"hello world" * 10, b"MZ" + b"\0" * 0x3E):
            with self.assertRaises(pe_imports.NotPE):
                pe_imports.imports(data)

    def test_system_names(self):
        for name in ("KERNEL32.dll", "api-ms-win-crt-runtime-l1-1-0.dll", "MSVCP140.dll", "nvcuda.dll"):
            self.assertTrue(pe_imports.is_system(name), name)
        for name in ("cudart64_12.dll", "ceres.dll", "msvcp140d.dll"):
            self.assertFalse(pe_imports.is_system(name), name)


class Closure(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        self.av, self.vcpkg, self.cuda, self.win = (root / n for n in ("av", "vcpkg", "cuda", "win"))
        for d in (self.av, self.vcpkg, self.cuda, self.win):
            d.mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def put(self, folder: Path, name: str, imports=(), delay=()):
        path = folder / name
        path.write_bytes(make_pe(list(imports), list(delay)))
        return path

    def test_follows_imports_through_the_search_path(self):
        exe = self.put(self.av, "aliceVision_meshing.exe", ["aliceVision_mesh.dll", "KERNEL32.dll", "MSVCP140.dll"])
        self.put(self.av, "aliceVision_mesh.dll", ["geogram.dll"], ["cudart64_12.dll"])
        self.put(self.vcpkg, "geogram.dll", ["api-ms-win-crt-heap-l1-1-0.dll", "missing.dll"])
        self.put(self.cuda, "cudart64_12.dll", ["KERNEL32.dll"])
        self.put(self.win, "dxcore.dll")
        self.put(self.vcpkg, "python313.dll")
        self.put(self.vcpkg, "unused.dll")
        mod = self.put(self.vcpkg, "mod.pyd", ["python313.dll", "dxcore.dll"])
        c = pe_imports.closure([exe, mod], [self.av, self.vcpkg, self.cuda], [self.win])
        self.assertEqual(sorted(c.found), ["alicevision_mesh.dll", "cudart64_12.dll", "geogram.dll"])
        self.assertEqual(c.found["geogram.dll"], self.vcpkg / "geogram.dll")
        self.assertEqual(c.missing, {"missing.dll": "geogram.dll"})
        self.assertEqual(c.python, {"python313.dll"})
        self.assertIn("dxcore.dll", c.system)
        self.assertIn("kernel32.dll", c.system)
        self.assertIn("msvcp140.dll", c.system)
        self.assertNotIn("unused.dll", c.found)

    def test_first_folder_in_the_search_path_wins(self):
        exe = self.put(self.av, "a.exe", ["zlib1.dll"])
        self.put(self.av, "zlib1.dll")
        self.put(self.vcpkg, "zlib1.dll")
        c = pe_imports.closure([exe], [self.av, self.vcpkg])
        self.assertEqual(c.found["zlib1.dll"], self.av / "zlib1.dll")

    def test_cycles_terminate(self):
        exe = self.put(self.av, "a.exe", ["x.dll"])
        self.put(self.av, "x.dll", ["y.dll"])
        self.put(self.av, "y.dll", ["x.dll"])
        c = pe_imports.closure([exe], [self.av])
        self.assertEqual(sorted(c.found), ["x.dll", "y.dll"])


if __name__ == "__main__":
    unittest.main()
