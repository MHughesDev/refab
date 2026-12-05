# Our own engine pack, and the licences allowed in native libraries

## Status
Accepted (2026-12-03). Amends ADR-0032 (how the engine pack and the CAD kernel reach the PC; the "other GPU" tier) and ADR-0013 (licences allowed in shipped native code). Follows the P1 audit, `docs/research/photos-to-cad-licences.md` and `docs/research/gpu-tiers.md`. Extended by ADR-0039 (the notice-only licences also apply to the workers' Python packages) and ADR-0041 (Qhull, BSD-3-Clause-LBNL and Apache-2.0 WITH LLVM-exception in the workers' native files, for SciPy).

## Context and Problem Statement
The P1 audit found that the packages we planned to ship, as published, carry code our policy forbids:
- AliceVision's official Windows release has GPL code (SuiteSparse CHOLMOD and SPQR, through Ceres), LGPL code (CXSparse, FFmpeg, LibRaw, libquadmath), the GCC runtime, and ONNX models with no stated licence.
- The `cadquery-ocp` wheel bundles FreeImage (GPL or FIPL) and LibRaw (LGPL), and renames the Open CASCADE DLLs with hashes, which defeats ADR-0032's "replaceable".
- MeshroomCL, ADR-0032's example of an OpenCL path for AMD and Intel GPUs, has no licence grant.
- Native code inside allowed packages uses licences our allow-list does not name yet: notice-only licences (BSL-1.0, IJG, libpng-2.0, libtiff, bzip2-1.0.6, 0BSD, FTL, MIT-CMU), EPL-1.0 (Coin-OR, which structure from motion needs), the GCC runtime under its exception (in NumPy and SciPy), NVIDIA's CUDA runtime libraries, and the Microsoft C++ runtime.
- `pip-licenses` reads package metadata only, so CI cannot see native libraries bundled in wheels.

## Decision Drivers
- Nothing GPL or AGPL ships, and LGPL only as ADR-0032 allows for Open CASCADE.
- The owner's core feature still works on every PC.
- Licences checked by CI, not by memory.

## Considered Options
1. **Build our own engine pack and OCP wheel without the forbidden parts; allow a named set of notice-only and file-level licences in native code; check native files in CI** (chosen).
2. Ship the official release and wheels as published: GPL and LGPL code would ship.
3. Drop photogrammetry until a clean release exists: against the owner's direction.

## Decision Outcome
Chosen: option 1.

**Our own engine pack.** CI builds it on Windows from an AliceVision 3.3.x release tag, with vcpkg, as the audit recommends: Ceres without SuiteSparse; AliceVision with OpenCV, ONNX and USD off; OpenImageIO without FFmpeg, LibRaw and FreeType; no MinGW Fortran. It holds only the command-line programs our pipelines run, their DLLs, the camera sensor database and the notices; no Meshroom, Qt, Python or models. The build lists every DLL with its licence from vcpkg's copyright files and fails on GPL, LGPL, AGPL or unknown. ADR-0032's other option, the official release as published, is withdrawn.

**Our own OCP build.** The CAD worker uses an OCP wheel we build from source, with Open CASCADE built without FreeImage (so no LibRaw) and its DLLs under their real names in their own folder, with the licence files. build123d stays from PyPI.

**Not used:** Open3D (statically links libraries without notices) and `opencv-python` as published (FFmpeg, Intel IPP). The mesh worker uses trimesh, manifold3d, NumPy and SciPy. The scale card uses markers the engine pack detects itself (CCTag, MPL-2.0), not OpenCV.

**The "other GPU" tier.** No allowed engine runs depth maps on AMD or Intel GPUs on Windows today. Those PCs, and PCs with no GPU, run the CPU tier: a coarser draft scan, said plainly before a scan, with the measurements path offered. GPU detection still reports the graphics card, so the tier can rise when an allowed engine exists. AliceVision's SYCL depth maps are re-audited when released.

**Licences allowed in shipped native code** (inside the Windows install only; the allow-list for the app is unchanged):
- Notice-only: BSL-1.0, IJG, libpng-2.0, libtiff, bzip2-1.0.6, 0BSD, FTL, MIT-CMU. Their notices ship with the install.
- EPL-1.0, like MPL-2.0: unmodified, and any change to its files is published. Today only Coin-OR (Clp, CoinUtils, Osi) in the engine pack.
- GPL-3.0-or-later WITH GCC-exception-3.1, only for compiler runtime code built into a library (for example OpenBLAS inside NumPy and SciPy). Never GPL code in any other form.
- NVIDIA's CUDA runtime libraries listed in the CUDA EULA's Attachment A, unmodified, inside the engine pack only, under the EULA's conditions; the M4 legal review covers them.
- The Microsoft C++ runtime, under Visual Studio's redistribution terms.

**CI checks native files.** A second licence check lists every DLL and `.pyd` in the workers' environment and the engine pack and maps each to a reviewed licence in a committed list; an unlisted file fails. The Python checker learns the licence spellings the audit found (`Apache 2.0`, packages reporting UNKNOWN with a licence file).

## Consequences
- Good: everything shipped fits the policy, and CI proves it for native code as well as packages.
- Good: Open CASCADE stays replaceable, as ADR-0032 requires.
- Bad: CI builds AliceVision and OCP from source on Windows: hours, cached. Bundle adjustment without SuiteSparse is slower (to measure on the test scans).
- Bad: AMD and Intel GPUs get the CPU tier's quality until an allowed GPU engine exists.
- Bad: the CUDA EULA is a proprietary licence inside an optional part of an MIT project. It never touches Refab's own code, and the engine pack is optional.
