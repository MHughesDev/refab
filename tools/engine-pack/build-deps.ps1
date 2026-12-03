# Build the engine pack's native dependencies with vcpkg (P1-15). Windows, PowerShell 7.
#
#   pwsh tools/engine-pack/build-deps.ps1 -Work C:\ep
#
# 1. Clone microsoft/vcpkg at $env:VCPKG_COMMIT (the baseline AliceVision v3.3.7
#    pins) and bootstrap it.
# 2. Clone AliceVision at $env:ALICEVISION_TAG (for its overlay ports).
# 3. liblemon's source: clone $env:LEMON_CHANGESET with Mercurial (pinned
#    $env:MERCURIAL_VERSION), and archive it reproducibly (lemon_source.py checks
#    `hg id -i` is exactly that changeset and prints the archive's SHA512).
# 4. Make the overlay folder (prepare_overlays.py: Refab's lapack, patched
#    openblas, geogram and kubazip, AliceVision's ports, liblemon on the archive).
# 5. vcpkg install from tools/engine-pack/vcpkg.json with the x64-windows-refab
#    triplet, release only, with a files binary cache in $env:VCPKG_CACHE that
#    the workflow saves and restores.
# Pinned versions live in .github/workflows/engine-pack.yml (env).

param(
    [Parameter(Mandatory = $true)][string]$Work
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

$Here = $PSScriptRoot
foreach ($name in 'VCPKG_COMMIT', 'ALICEVISION_TAG', 'ALICEVISION_COMMIT', 'VCPKG_CACHE', 'LEMON_CHANGESET', 'MERCURIAL_VERSION') {
    if (-not [Environment]::GetEnvironmentVariable($name)) { throw "$name is not set" }
}
New-Item -ItemType Directory -Force -Path $Work, $env:VCPKG_CACHE | Out-Null

# 1. vcpkg at the pinned commit. Full history: vcpkg resolves versions from git.
$Vcpkg = Join-Path $Work 'vcpkg'
if (-not (Test-Path "$Vcpkg\.git")) {
    git clone --quiet https://github.com/microsoft/vcpkg.git $Vcpkg
}
git -C $Vcpkg fetch --quiet origin
git -C $Vcpkg checkout --quiet --force $env:VCPKG_COMMIT
& "$Vcpkg\bootstrap-vcpkg.bat" -disableMetrics

# 2. AliceVision at the pinned tag; the tag must still point at the pinned commit.
$Av = Join-Path $Work 'alicevision'
if (-not (Test-Path "$Av\.git")) {
    git clone --quiet --depth 1 --branch $env:ALICEVISION_TAG https://github.com/alicevision/AliceVision.git $Av
}
$head = (git -C $Av rev-parse HEAD).Trim()
if ($head -ne $env:ALICEVISION_COMMIT) { throw "AliceVision $env:ALICEVISION_TAG is $head, expected $env:ALICEVISION_COMMIT" }

# 3. liblemon's source. The changeset ID is a hash over the whole tree, so the
#    check in lemon_source.py is the integrity check; never an unchecked download.
python -m pip install --quiet --disable-pip-version-check "mercurial==$env:MERCURIAL_VERSION"
$HgScripts = (python -c "import sysconfig; print(sysconfig.get_path('scripts'))").Trim()
$env:PATH = "$HgScripts;$env:PATH"
hg version --quiet
$LemonHg = Join-Path $Work 'lemon-hg'
if (Test-Path $LemonHg) { Remove-Item -Recurse -Force $LemonHg }
# lemon.cs.elte.hu is a single university server that sometimes times out:
# try a few times, a minute apart. The changeset check below still decides.
$Cloned = $false
foreach ($Attempt in 1..4) {
    if (Test-Path $LemonHg) { Remove-Item -Recurse -Force $LemonHg }
    try {
        hg clone --quiet -r $env:LEMON_CHANGESET http://lemon.cs.elte.hu/hg/lemon $LemonHg
        $Cloned = $true
        break
    } catch {
        Write-Host "liblemon clone attempt $Attempt failed: $_"
    }
    if ($Attempt -eq 4) { break }
    Start-Sleep -Seconds (60 * $Attempt)
}
if (-not $Cloned) { throw "could not clone liblemon from lemon.cs.elte.hu after 4 attempts" }
$LemonZip = Join-Path $Work "lemon-src\lemon-$env:LEMON_CHANGESET.zip"
$LemonSha = (python "$Here\lemon_source.py" --repo $LemonHg --rev $env:LEMON_CHANGESET --out $LemonZip).Trim()
Write-Host "liblemon $env:LEMON_CHANGESET archive SHA512 $LemonSha"

# 4. Overlay ports.
$Overlays = Join-Path $Work 'overlays'
python "$Here\prepare_overlays.py" --vcpkg $Vcpkg --alicevision-src $Av --out $Overlays `
    --liblemon-archive $LemonZip --liblemon-sha512 $LemonSha

# 5. Install. Short roots: some ports break on long Windows paths.
$env:VCPKG_BINARY_SOURCES = "clear;files,$env:VCPKG_CACHE,readwrite"
$env:VCPKG_DISABLE_METRICS = '1'
& "$Vcpkg\vcpkg.exe" install `
    --x-manifest-root="$Here" `
    --x-install-root="$Work\installed" `
    --x-buildtrees-root="$Work\bt" `
    --x-packages-root="$Work\pk" `
    --downloads-root="$Work\dl" `
    --overlay-ports="$Overlays" `
    --overlay-triplets="$Here\triplets" `
    --triplet=x64-windows-refab `
    --host-triplet=x64-windows-refab `
    --clean-after-build `
    --no-print-usage

# What vcpkg installed (port_version_triplet), for the logs; licences.py reads the same files.
Get-ChildItem "$Work\installed\vcpkg\info" -Name | Tee-Object "$Work\vcpkg-list.txt"
