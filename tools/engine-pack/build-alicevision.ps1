# Build and install AliceVision for the engine pack (P1-15). Windows, PowerShell 7.
#
#   pwsh tools/engine-pack/build-alicevision.ps1 -Work C:\ep
#
# Needs build-deps.ps1 to have run with the same -Work (vcpkg, the AliceVision
# checkout and the installed dependencies) and the CUDA toolkit on PATH (nvcc).
# Configures AliceVision's root CMakeLists.txt against vcpkg's installed tree
# (manifest mode off) with Ninja inside the Visual Studio x64 developer shell,
# builds Release and installs into <Work>\av-install.
#
# The switches follow the P1 audit (docs/research/photos-to-cad-licences.md):
# OpenCV on without contrib (CCTag needs it, ADR-0052); no ONNX Runtime, USD, SYCL, AprilTag, LiDAR (E57),
# segmentation, uncertainty (Ceres internals) or Python binding; Ceres
# without SuiteSparse. CUDA, CCTag, PopSift and Alembic on.

param(
    [Parameter(Mandatory = $true)][string]$Work
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

$Vcpkg = Join-Path $Work 'vcpkg'
$Av = Join-Path $Work 'alicevision'
$Build = Join-Path $Work 'av-build'
$Install = Join-Path $Work 'av-install'

# The Visual Studio developer shell (cl.exe, link.exe, Ninja) for x64.
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = (& $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath).Trim()
Import-Module "$vs\Common7\Tools\Microsoft.VisualStudio.DevShell.dll"
Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-arch=x64 -host_arch=x64' | Out-Null
Write-Host "Visual Studio: $vs"
Write-Host "cl: $((Get-Command cl.exe).Source)"
nvcc --version

$options = @(
    "-DCMAKE_TOOLCHAIN_FILE=$Vcpkg\scripts\buildsystems\vcpkg.cmake",
    "-DVCPKG_MANIFEST_MODE=OFF",
    "-DVCPKG_INSTALLED_DIR=$Work\installed",
    "-DVCPKG_TARGET_TRIPLET=x64-windows-refab",
    "-DCMAKE_BUILD_TYPE=Release",
    "-DCMAKE_INSTALL_PREFIX=$Install",
    "-DBUILD_SHARED_LIBS=ON",
    "-DTARGET_ARCHITECTURE=core",
    "-DALICEVISION_BUILD_DEPENDENCIES=OFF",
    "-DALICEVISION_INSTALL_MESHROOM_PLUGIN=OFF",
    "-DALICEVISION_BUILD_TESTS=OFF",
    "-DALICEVISION_BUILD_DOC=OFF",
    "-DALICEVISION_BUILD_SWIG_BINDING=OFF",
    "-DALICEVISION_BUILD_LIDAR=OFF",
    "-DALICEVISION_BUILD_SEGMENTATION=OFF",
    "-DALICEVISION_USE_CUDA=ON",
    "-DALICEVISION_USE_CCTAG=ON",
    "-DALICEVISION_USE_POPSIFT=ON",
    "-DALICEVISION_USE_ALEMBIC=ON",
    "-DALICEVISION_USE_OPENCV=ON",       # CCTag needs it (ADR-0052); AliceVision's contrib algorithms stay off (ADR-0054)
    "-DALICEVISION_USE_OPENCV_CONTRIB=OFF",
    "-DALICEVISION_USE_OCVSIFT=OFF",
    "-DALICEVISION_USE_ONNX=OFF",
    "-DALICEVISION_USE_USD=OFF",
    "-DALICEVISION_USE_SYCL=OFF",
    "-DALICEVISION_USE_APRILTAG=OFF",
    "-DALICEVISION_USE_UNCERTAINTYTE=OFF",
    "-DALICEVISION_REQUIRE_CERES_WITH_SUITESPARSE=OFF",
    "-DBOOST_NO_CXX11=ON"
)
cmake -S $Av -B $Build -G Ninja @options
cmake --build $Build --config Release --parallel
cmake --install $Build --config Release

# The programs the pack needs must exist; assemble.py checks again, with the full list.
Get-ChildItem "$Install\bin" -Filter 'aliceVision_*.exe' -Name | Sort-Object | Write-Host
