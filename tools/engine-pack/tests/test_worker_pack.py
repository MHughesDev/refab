"""The workers folder's CAD packages (services/workers/packaging/package.py,
P1-18): build123d ships with Refab's own OCP wheel, never PyPI's
cadquery-ocp(-novtk), which bundles FreeImage and LibRaw (ADR-0032)."""

from __future__ import annotations

import importlib.util
import shutil
import subprocess
import tempfile
import unittest
import zipfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
PACKAGE = REPO / "services" / "workers" / "packaging" / "package.py"

_spec = importlib.util.spec_from_file_location("workers_package", PACKAGE)
package = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(package)

OURS = "cadquery_ocp_novtk-8.0.1.1.0+refab.1-cp313-cp313-win_amd64.whl"


def wheel(folder: Path, name: str, files: list[str]) -> Path:
    path = folder / name
    with zipfile.ZipFile(path, "w") as z:
        for f in files:
            z.writestr(f, b"")
    return path


def export(cad: bool) -> str:
    """The pack's requirements as `uv export` writes them from uv.lock."""
    args = package.export_args(package.dev_group(), cad)
    out = subprocess.run(["uv", *args], cwd=REPO, check=True, capture_output=True, text=True)
    return out.stdout


class WorkerPack(unittest.TestCase):
    def test_worker_pack_has_build123d_and_our_ocp_not_pypi_ocp(self):
        # The export keeps build123d and prunes every PyPI OCP wheel and the
        # rest of the dev group.
        dev = package.dev_group()
        self.assertIn("build123d", dev)
        args = package.export_args(dev, cad=True)
        pruned = {args[i + 1] for i, a in enumerate(args) if a == "--prune"}
        self.assertIn("cadquery-ocp", pruned)
        self.assertIn("cadquery-ocp-novtk", pruned)
        self.assertIn("pytest", pruned)
        self.assertNotIn("build123d", pruned)

        # The requirements check: build123d in, PyPI OCP out.
        good = "build123d==0.13.0 \\\n    --hash=sha256:00\nnumpy==2.5.5\n"
        package.check_requirements(good)
        with self.assertRaises(package.PackagingError):
            package.check_requirements("numpy==2.5.5\n")
        with self.assertRaises(package.PackagingError):
            package.check_requirements(good + "cadquery-ocp-novtk==7.8.1.1\n")
        with self.assertRaises(package.PackagingError):
            package.check_requirements(good + "cadquery_ocp==7.8.1.1\n")

        # Our wheel passes by name and content; PyPI's, or one with FreeImage
        # or without OCCT under its real names, does not.
        with tempfile.TemporaryDirectory() as d:
            folder = Path(d)
            ok = wheel(folder, OURS, ["OCP/__init__.py", "OCP/occt/TKernel.dll", "OCP/occt/TKBRep.dll"])
            self.assertEqual(package.check_ocp_wheel(ok), "8.0.1.1.0+refab.1")
            pypi = wheel(folder, "cadquery_ocp_novtk-7.8.1.1-cp313-cp313-win_amd64.whl",
                         ["OCP/occt/TKernel.dll"])
            with self.assertRaises(package.PackagingError):
                package.check_ocp_wheel(pypi)
            sub = folder / "freeimage"
            sub.mkdir()
            free = wheel(sub, OURS, ["OCP/occt/TKernel.dll", "cadquery_ocp_novtk.libs/FreeImage-3.dll"])
            with self.assertRaises(package.PackagingError):
                package.check_ocp_wheel(free)
            sub = folder / "renamed"
            sub.mkdir()
            renamed = wheel(sub, OURS, ["OCP/TKernel-abc123.dll"])
            with self.assertRaises(package.PackagingError):
                package.check_ocp_wheel(renamed)

        # The same from the real lock, when uv is here.
        if shutil.which("uv") is None:
            self.skipTest("uv not on PATH: the export from uv.lock is not checked")
        with_cad = export(cad=True)
        package.check_requirements(with_cad, cad=True)
        names = package.requirement_names(with_cad)
        self.assertNotIn("pytest", names)
        without = export(cad=False)
        package.check_requirements(without, cad=False)

    def test_without_the_ocp_wheel_build123d_stays_out(self):
        args = package.export_args(["pytest", "build123d", "cadquery-ocp-novtk"], cad=False)
        pruned = {args[i + 1] for i, a in enumerate(args) if a == "--prune"}
        self.assertEqual(pruned, {"pytest", "build123d", "cadquery-ocp", "cadquery-ocp-novtk"})
        package.check_requirements("numpy==2.5.5\n", cad=False)
        with self.assertRaises(package.PackagingError):
            package.check_requirements("build123d==0.13.0\n", cad=False)


if __name__ == "__main__":
    unittest.main()
