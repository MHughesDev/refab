"""Unit tests of strip_vtk.py on a miniature of OCP's generated sources (P1-15)."""

from __future__ import annotations

import io
import sys
import tempfile
import unittest
from contextlib import redirect_stderr
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import strip_vtk  # noqa: E402

# The shape of OCP 8.0.1.1's CMakeLists.txt, shortened.
CMAKE = """cmake_minimum_required( VERSION 3.17 )
project( OCP LANGUAGES CXX )
find_package (Python REQUIRED COMPONENTS Interpreter Development)
find_package( fmt  REQUIRED )
find_package( pybind11 REQUIRED )
find_package( VTK REQUIRED
  COMPONENTS
    WrappingPythonCore
    RenderingCore
  OPTIONAL_COMPONENTS
    mpi
)
message(STATUS "VTK ${VTK_VERSION} found")
find_package( OpenCASCADE REQUIRED )
add_library( OCP MODULE ${CPP_FILES} )
target_link_libraries( OCP PRIVATE pybind11::pybind11 VTK::WrappingPythonCore VTK::RenderingCore fmt::fmt)
"""

OCP_CPP = """#include <pybind11/pybind11.h>
void register_gp(py::module&);
void register_IVtk(py::module&);
void register_IVtkOCC_enums(py::module&);
PYBIND11_MODULE(OCP, m) {
    register_gp(m);
    register_IVtk(m);
    register_IVtkOCC_enums(m);
}
"""

COLLECTIONS = """#include <gp_Pnt.hxx>
#include <IVtk_Types.hxx>
    register_template_NCollection_List<gp_Pnt>(m,"List_gp_Pnt");
    register_template_NCollection_List<IVtk_IdType>(m,"List_IVtk_IdType");
    preregister_template_NCollection_Map<IVtk_IdType>(m,"Map_IVtk_IdType");
"""


class StripVtk(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.src = Path(self.tmp.name)
        (self.src / "CMakeLists.txt").write_text(CMAKE)
        (self.src / "OCP.cpp").write_text(OCP_CPP)
        (self.src / "collections_3.cpp").write_text(COLLECTIONS)
        (self.src / "gp.cpp").write_text("// gp\n")
        for name in ("IVtk.cpp", "IVtkOCC.cpp", "IVtkOCC_pre.cpp", "IVtkOCC_tmpl.hxx"):
            (self.src / name).write_text("// vtk\n")

    def tearDown(self):
        self.tmp.cleanup()

    def test_strips_cmake_sources_and_files(self):
        result = strip_vtk.strip(self.src)
        cmake = (self.src / "CMakeLists.txt").read_text()
        self.assertNotIn("VTK", cmake)
        self.assertIn("find_package( OpenCASCADE REQUIRED )", cmake)
        self.assertIn("target_link_libraries( OCP PRIVATE pybind11::pybind11 fmt::fmt-header-only)", cmake)
        self.assertEqual(result["files_removed"], ["IVtk.cpp", "IVtkOCC.cpp", "IVtkOCC_pre.cpp", "IVtkOCC_tmpl.hxx"])
        self.assertEqual(result["lines_removed"], 7)
        ocp = (self.src / "OCP.cpp").read_text()
        self.assertIn("register_gp(m);", ocp)
        self.assertNotIn("IVtk", ocp)
        coll = (self.src / "collections_3.cpp").read_text()
        self.assertEqual(coll, '#include <gp_Pnt.hxx>\n    register_template_NCollection_List<gp_Pnt>(m,"List_gp_Pnt");\n')
        self.assertEqual((self.src / "gp.cpp").read_text(), "// gp\n")

    def test_runs_once_only(self):
        strip_vtk.strip(self.src)
        with self.assertRaisesRegex(strip_vtk.StripError, "find_package"):
            strip_vtk.strip(self.src)

    def test_unknown_ivtk_use_fails(self):
        (self.src / "other.cpp").write_text("auto x = IVtk_Something();\n")
        with self.assertRaisesRegex(strip_vtk.StripError, "other.cpp still names IVtk"):
            strip_vtk.strip(self.src)

    def test_fmt_target_must_be_there_once(self):
        with self.assertRaisesRegex(strip_vtk.StripError, "fmt::fmt"):
            strip_vtk.strip_cmake(CMAKE.replace(" fmt::fmt)", ")"))

    def test_main_reports_errors(self):
        (self.src / "CMakeLists.txt").write_text("project(OCP)\n")
        with redirect_stderr(io.StringIO()):
            self.assertEqual(strip_vtk.main([str(self.src)]), 1)
            self.assertEqual(strip_vtk.main([]), 2)


if __name__ == "__main__":
    unittest.main()
