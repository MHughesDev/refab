# Build Refab's OCP wheel: Open CASCADE without FreeImage, then OCP without VTK (P1-15).
# Windows, PowerShell 7, from the repository root.
#
#   pwsh tools/ocp-wheel/build-ocp.ps1 -Work C:\ow
#
# Pinned versions come from the environment (.github/workflows/engine-pack.yml):
# VCPKG_COMMIT, OCCT_TAG, OCCT_COMMIT, OCCT_SRC_TAR_SHA256, OCP_VERSION,
# OCP_SRC_SHA256, PYBIND11_VERSION, PYTHON_VERSION, WHEEL_VERSION. Steps:
#   1. vcpkg (pinned commit): FreeType (no extras), RapidJSON, fmt.
#   2. Open CASCADE from its tag, cloned with core.autocrlf off and checked to
#      be exactly OCCT_COMMIT; its exact source archive (occt_source.py,
#      ADR-0043) into $Work\occt-source, checked against OCCT_SRC_TAR_SHA256;
#      then configured against that vcpkg tree with FreeImage, FFmpeg, TBB,
#      VTK, OpenVR, Draco, Tcl/Tk and Draw off.
#   3. OCP's generated sources from its release (checked by SHA-256), VTK
#      stripped (strip_vtk.py), built with pybind11 for CPython 3.13.
#   4. The wheel: make_wheel.py stage, tree and pack.
# The workflow then runs the licence list and check_import.py on the result.

param(
    [Parameter(Mandatory = $true)][string]$Work
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$Here = $PSScriptRoot
foreach ($name in 'VCPKG_COMMIT', 'VCPKG_CACHE', 'OCCT_TAG', 'OCCT_COMMIT', 'OCCT_SRC_TAR_SHA256', 'OCCT_VERSION', 'OCP_VERSION', 'OCP_SRC_SHA256', 'PYBIND11_VERSION', 'PYTHON_VERSION', 'WHEEL_VERSION') {
    if (-not [Environment]::GetEnvironmentVariable($name)) { throw "$name is not set" }
}
New-Item -ItemType Directory -Force -Path $Work, $env:VCPKG_CACHE | Out-Null

# The Visual Studio developer shell (cl.exe, Ninja) for x64.
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = (& $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath).Trim()
Import-Module "$vs\Common7\Tools\Microsoft.VisualStudio.DevShell.dll"
Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-arch=x64 -host_arch=x64' | Out-Null

# 1. vcpkg.
$Vcpkg = Join-Path $Work 'vcpkg'
if (-not (Test-Path "$Vcpkg\.git")) {
    git clone --quiet https://github.com/microsoft/vcpkg.git $Vcpkg
}
git -C $Vcpkg fetch --quiet origin
git -C $Vcpkg checkout --quiet --force $env:VCPKG_COMMIT
& "$Vcpkg\bootstrap-vcpkg.bat" -disableMetrics
$Installed = Join-Path $Work 'installed'
$env:VCPKG_BINARY_SOURCES = "clear;files,$env:VCPKG_CACHE,readwrite"
& "$Vcpkg\vcpkg.exe" install `
    --x-manifest-root="$Here" `
    --x-install-root="$Installed" `
    --x-buildtrees-root="$Work\bt" `
    --x-packages-root="$Work\pk" `
    --downloads-root="$Work\dl" `
    --overlay-triplets="$Here\..\engine-pack\triplets" `
    --triplet=x64-windows-refab `
    --host-triplet=x64-windows-refab `
    --clean-after-build `
    --no-print-usage
$Triplet = Join-Path $Installed 'x64-windows-refab'

# 2. Open CASCADE. BUILD_USE_VCPKG finds FreeType and RapidJSON in the vcpkg tree
#    (manifest mode off: nothing else is installed). The Unix layout puts the DLLs
#    in bin\ under their plain names.
$Occt = Join-Path $Work 'occt'
if (-not (Test-Path "$Occt\.git")) {
    # core.autocrlf off (kept in the clone's config): the files as the repository's own .gitattributes check
    # them out, the same bytes occt_source.py archives on any platform.
    git clone --quiet --config core.autocrlf=false --depth 1 --branch $env:OCCT_TAG https://github.com/Open-Cascade-SAS/OCCT.git $Occt
}
# The exact source (LGPL-2.1 section 6, ADR-0043): the clone must be the pinned
# commit, unchanged; the archive's tar must match its pin. The release publishes
# it beside the installer.
$Py313 = (uv python find $env:PYTHON_VERSION).Trim()
& $Py313 -I "$Here\occt_source.py" make --repo $Occt --commit $env:OCCT_COMMIT `
    --version $env:OCCT_VERSION --tag $env:OCCT_TAG --tar-sha256 $env:OCCT_SRC_TAR_SHA256 `
    --out (Join-Path $Work 'occt-source')
$OcctInstall = Join-Path $Work 'occt-install'
if (-not (Test-Path "$OcctInstall\bin\TKernel.dll")) {
    cmake -S $Occt -B "$Work\occt-build" -G Ninja `
        "-DCMAKE_TOOLCHAIN_FILE=$Vcpkg\scripts\buildsystems\vcpkg.cmake" `
        -DBUILD_USE_VCPKG=ON -DVCPKG_MANIFEST_MODE=OFF `
        "-DVCPKG_INSTALLED_DIR=$Installed" -DVCPKG_TARGET_TRIPLET=x64-windows-refab `
        -DCMAKE_BUILD_TYPE=Release "-DCMAKE_INSTALL_PREFIX=$OcctInstall" -DINSTALL_DIR_LAYOUT=Unix `
        "-DCMAKE_POLICY_VERSION_MINIMUM=3.5" -DBUILD_CPP_STANDARD=C++17 `
        -DBUILD_LIBRARY_TYPE=Shared -DBUILD_OPT_PROFILE=Production -DBUILD_RELEASE_DISABLE_EXCEPTIONS=OFF `
        -DBUILD_MODULE_Draw=OFF -DUSE_TK=OFF `
        -DUSE_FREEIMAGE=OFF -DUSE_FFMPEG=OFF -DUSE_TBB=OFF -DUSE_VTK=OFF -DUSE_OPENVR=OFF `
        -DUSE_DRACO=OFF -DUSE_EIGEN=OFF -DUSE_FREETYPE=ON -DUSE_RAPIDJSON=ON
    cmake --build "$Work\occt-build" --parallel
    cmake --install "$Work\occt-build"
}
$OcctBin = Join-Path $OcctInstall 'bin'
if (Get-ChildItem $OcctInstall -Recurse -Filter '*FreeImage*') { throw 'FreeImage is in the OCCT install' }

# 3. OCP: the release's generated sources, checked, VTK stripped, built.
$Py = (uv python find $env:PYTHON_VERSION).Trim()
$Venv = Join-Path $Work 'venv'
uv venv --python $Py $Venv
$VenvPy = Join-Path $Venv 'Scripts\python.exe'
uv pip install --python $VenvPy "pybind11==$env:PYBIND11_VERSION"
$zip = Join-Path $Work 'OCP_src_stubs_Windows.zip'
if (-not (Test-Path $zip)) {
    Invoke-WebRequest -Uri "https://github.com/CadQuery/OCP/releases/download/$env:OCP_VERSION/OCP_src_stubs_Windows.zip" -OutFile $zip
}
$sha = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLower()
if ($sha -ne $env:OCP_SRC_SHA256) { throw "OCP_src_stubs_Windows.zip is $sha, expected $env:OCP_SRC_SHA256" }
$Src = Join-Path $Work 'ocp-src'
if (Test-Path $Src) { Remove-Item -Recurse -Force $Src }
Expand-Archive $zip -DestinationPath $Src
Remove-Item -Recurse -Force "$Src\OCP-stubs" -ErrorAction SilentlyContinue
python "$Here\strip_vtk.py" $Src
Invoke-WebRequest -Uri "https://raw.githubusercontent.com/CadQuery/OCP/$env:OCP_VERSION/LICENSE" -OutFile "$Work\OCP-LICENSE.txt"

$pybind11Dir = (& $VenvPy -c "import pybind11; print(pybind11.get_cmake_dir())").Trim()
cmake -S $Src -B "$Work\ocp-build" -G Ninja `
    -DCMAKE_BUILD_TYPE=Release `
    "-DCMAKE_PREFIX_PATH=$Triplet" `
    "-DCMAKE_CXX_FLAGS=/DWIN32 /D_WINDOWS /GR /EHsc /utf-8 /DFMT_HEADER_ONLY /wd4834 /wd4996" `
    "-DPython_EXECUTABLE=$VenvPy" `
    "-DOpenCASCADE_DIR=$OcctInstall\lib\cmake\opencascade" `
    "-Dpybind11_DIR=$pybind11Dir"
cmake --build "$Work\ocp-build" --parallel
$Pyd = Get-ChildItem "$Work\ocp-build" -Filter 'OCP.*.pyd' | Select-Object -First 1
if (-not $Pyd) { throw 'OCP.*.pyd was not built' }

# 4. The wheel.
$Stage = Join-Path $Work 'stage'
$pybind11Licence = (& $VenvPy -c "import pathlib, pybind11; d = pathlib.Path(pybind11.__file__).parent.parent; print(next(d.glob('pybind11-*.dist-info/**/LICENSE*')))").Trim()
python "$Here\make_wheel.py" stage --pyd $Pyd.FullName --occt-bin $OcctBin `
    --vcpkg-installed $Installed --triplet x64-windows-refab `
    --system-dir "$env:SystemRoot\System32" `
    --notice "OCCT/LICENSE_LGPL_21.txt=$Occt\LICENSE_LGPL_21.txt" `
    --notice "OCCT/OCCT_LGPL_EXCEPTION.txt=$Occt\OCCT_LGPL_EXCEPTION.txt" `
    --notice "OCP/LICENSE=$Work\OCP-LICENSE.txt" `
    --notice "pybind11/LICENSE=$pybind11Licence" `
    --notice "fmt.txt=$Triplet\share\fmt\copyright" `
    --notice "rapidjson.txt=$Triplet\share\rapidjson\copyright" `
    --python-tag cp313 --occt-version $env:OCCT_VERSION --occt-tag $env:OCCT_TAG --occt-commit $env:OCCT_COMMIT `
    --ocp-version $env:OCP_VERSION `
    --out $Stage
& $VenvPy "$Here\make_wheel.py" tree --stage $Stage
python "$Here\make_wheel.py" pack --stage $Stage --version $env:WHEEL_VERSION --python-tag cp313 --out "$Work\dist"
