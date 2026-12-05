# Refab's vcpkg triplet for the engine pack and the OCP wheel (P1-15).
# Like vcpkg's community x64-windows-release, which AliceVision documents:
# 64-bit, DLLs, the dynamic MSVC runtime, release builds only.
set(VCPKG_TARGET_ARCHITECTURE x64)
set(VCPKG_CRT_LINKAGE dynamic)
set(VCPKG_LIBRARY_LINKAGE dynamic)
set(VCPKG_BUILD_TYPE release)

# Licence guard: Eigen refuses to compile any of its few non-MPL-2.0 files when
# EIGEN_MPL2_ONLY is defined, so no port can pull them in unnoticed.
set(VCPKG_C_FLAGS "")
set(VCPKG_CXX_FLAGS "/DEIGEN_MPL2_ONLY")
