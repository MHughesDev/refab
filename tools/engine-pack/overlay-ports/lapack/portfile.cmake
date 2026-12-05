# Refab overlay (P1-15): LAPACK is OpenBLAS, which our patched openblas port
# builds with its C translation of LAPACK (no Fortran compiler, no GCC runtime).
# This port installs nothing but the hooks that make find_package(LAPACK) and
# pkg-config resolve to OpenBLAS.
set(VCPKG_POLICY_EMPTY_PACKAGE enabled)

# FindLAPACK.cmake (CMake's own module) with BLA_VENDOR=OpenBLAS looks for
# LAPACK routines inside openblas.lib.
file(INSTALL "${CMAKE_CURRENT_LIST_DIR}/vcpkg-cmake-wrapper.cmake"
    DESTINATION "${CURRENT_PACKAGES_DIR}/share/lapack")

file(WRITE "${CURRENT_PACKAGES_DIR}/lib/pkgconfig/lapack.pc" [[
prefix=${pcfiledir}/../..
libdir=${prefix}/lib

Name: LAPACK
Description: LAPACK from OpenBLAS
Version:
Requires: openblas
]])
