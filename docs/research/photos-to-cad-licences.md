# Photos → CAD: licence audit (P1-02)

What ADR-0032 needs to know before anything ships: what the official AliceVision Windows release contains and under which licences, whether NVIDIA's CUDA libraries may be redistributed, whether MeshroomCL can be the "other GPU" tier, and what the Python CAD and mesh wheels and the embeddable CPython bring with them. GPU detection is in [gpu-tiers.md](gpu-tiers.md).

This is engineering research, **not legal advice**. Every claim cites a source from the list at the end (`[S1]` and so on), with its URL and the date it was read. The questions for the M4 legal review are at the end.

## How this was checked
- **Archives were not downloaded whole.** The zip central directory of each release was read with HTTP range requests (file names and sizes), and single small files (licence texts, a few DLLs) were extracted the same way. DLL imports and exports were read with `strings`.
- **Python wheels** were resolved and installed for Windows (`uv pip install --python-platform x86_64-pc-windows-msvc --python-version 3.13 --target ...`) on Linux, without running them. `pip-licenses==5.5.5 --format=json --from=all` (the version and flags `just licenses` uses) was run over them, and the output was fed to the repository's own checker (`check_licenses.py python`) [S28].
- **Hosts the session could not reach:** `zenodo.org` (where the official 2025.1.0 Windows zip is), `docs.nvidia.com`, `www.python.org`, `alicevision.org`, `meshroom-manual.readthedocs.io`, `docs.rs`, `packages.msys2.org`. What depends on them is marked **unverified**.

## Summary
| Question | Finding | Verdict |
|---|---|---|
| Official AliceVision Windows release | It ships GPL code (CHOLMOD's Supernodal, MatrixOps and Modify modules and SPQR, linked by Ceres), LGPL code (CXSparse, FFmpeg, LibRaw, libquadmath), the GCC runtime (GPL-3.0 with the GCC exception), Coin-OR under EPL-1.0, and ONNX models with no stated licence [S4][S5][S10] | **Not allowed** as published |
| Our own AliceVision build | Every non-allowed library can be left out with CMake or vcpkg options, except Coin-OR (EPL-1.0), which structure from motion requires [S8] | **Needs our own build**, plus an ADR for the notice-only licences, EPL-1.0 and NVIDIA's terms |
| NVIDIA CUDA libraries | cudart, cuBLAS, cuBLASLt, cuFFT, cuSPARSE, cuSOLVER, cuRAND and NPP are on the EULA's "distributable" list, with conditions [S17] | **OK under NVIDIA's EULA**, which needs an ADR and a lawyer (see below) |
| MeshroomCL | No licence grant, closed-source OpenCL programs, AGPL and GPL parts, no commits since 2021-10-29 [S20][S21] | **Not allowed** |
| cadquery-ocp-novtk wheel | Bundles OCCT 8.0.1, plus FreeImage (GPL or FIPL), LibRaw (LGPL-2.1 or CDDL-1.0) and FreeType, with no licence files. `pip-licenses` reports only "Apache-2.0" [S28][S30] | **Needs our own build** (OCCT without FreeImage) |
| build123d, trimesh, manifold3d | Permissive. build123d pulls in about 55 packages; the checker flags 4 of them, on licence names only [S28] | **OK**, after the fixes listed below |
| NumPy, SciPy | Their OpenBLAS DLL statically contains the GCC runtime (GPL-3.0-or-later WITH GCC-exception-3.1). `pip-licenses` does not report it [S31] | **OK only with an ADR** for the GCC runtime exception |
| opencv-python(-headless) | Ships FFmpeg (LGPL-2.1) as a DLL and Intel IPP (ISSL) linked in statically [S32] | **Not allowed** as published; ArUco does not need contrib |
| Open3D | Statically links Intel MKL (ISSL), WebRTC, Filament and librealsense; the wheel has no third-party notices [S26] | **Not allowed** as published; not needed |
| Windows embeddable CPython | PSF-2.0. It bundles OpenSSL, libffi, SQLite, bzip2, xz, zlib and mpdecimal; Tcl/Tk is not in the embeddable layout [S34] | **OK** |

## 1. The AliceVision Windows release

### What is published
- **Latest release: Meshroom 2025.1.0** (AliceVision 3.3.0), dated 2025-08-18. Its Windows binary, `Meshroom-2025.1.0-Windows.zip`, is hosted on Zenodo, not GitHub. The release note says the binaries "are built with CUDA-12 and are compatible with compute capability >= 5.0" [S1][S2]. Later patch tags (Meshroom up to v2025.1.8, AliceVision up to v3.3.7) have no Windows binaries attached [S2][S37].
- **The 2025.1.0 zip itself could not be inspected:** zenodo.org is blocked in this session [S3]. Three measured stand-ins were used instead:
  1. **Meshroom 2023.3.0** Windows zip, the previous official release, on GitHub: 1.49 GB, 2,922 entries [S4].
  2. **`aliceVisionDeps-2025.07.08.zip`**, the prebuilt vcpkg dependency tree. AliceVision 3.3.0's INSTALL.md names it as the archive to build against, "built with CUDA 12.5.0" [S6]. Its `installed/vcpkg/status` lists every port, version and feature, and each port's licence is in `share/<port>/copyright` [S5].
  3. **The Meshroom nightly of 2026-12-02** (`Meshroom-2026.12.02-2587c56-windows-full.zip`, AliceVision develop): 640 MB, 10,727 entries [S10][S11].
- In 2023.3.0, `aliceVision/bin` holds 1.9 GB uncompressed. Of that, 951 MB is CUDA libraries and 778 MB is OpenCV's CUDA modules [S4]. The nightly leaves NVIDIA's DLLs out on purpose: its bundling script excludes `cublas*`, `cufft*`, `curand*`, `cusolver*`, `cusparse*`, `npp*` and `cudart*`, which "require CUDA to be installed on the target machine" [S10][S12].

### Library by library
One row per library found in the release (2023.3.0 bundle, the 2025.07.08 dependency tree, or the 2026-12-02 nightly). "In" says where it was seen: **23** = the 2023.3.0 bundle, **D25** = the 2025.07.08 dependency archive, **N** = the nightly bundle.

Verdicts:
- **OK**: the licence is in `permissive.txt`.
- **OK (ADR: X)**: a notice-only permissive licence that is not in `permissive.txt` yet, so an ADR must add it.
- **Needs our own build**: the library can be left out, or swapped, with a build option.
- **Not allowed**: it cannot ship.

| Library (DLL) | In | Licence | Source | Verdict |
|---|---|---|---|---|
| AliceVision (`aliceVision_*.dll/.exe`) | 23, N | MPL-2.0; libmv-derived parts MIT; kvld BSD-2-Clause | [S7] | OK (MPL-2.0 is file-level) |
| Alembic (`Alembic.dll`) | 23, D25, N | BSD-3-Clause | [S7][S5] | OK |
| assimp (`assimp-vc14x-mt.dll`) | 23, D25, N | BSD-3-Clause | [S5] | OK |
| Boost 1.83 / 1.86 / 1.92 (`boost_*.dll`) | 23, D25, N | BSL-1.0 | [S7][S5] | OK (ADR: BSL-1.0) |
| LEMON (static) | D25 | BSL-1.0 | [S5] | OK (ADR: BSL-1.0) |
| libE57Format (`E57Format.dll`) | D25, N | BSL-1.0 | [S5] | OK (ADR: BSL-1.0); only needed for E57 lidar import |
| polyclipping (via assimp) | D25 | BSL-1.0 | [S5] | OK (ADR: BSL-1.0) |
| CCTag (`CCTag.dll`) | 23, D25, N | MPL-2.0 | [S5] | OK |
| PopSift (`popsift.dll`) | 23, D25, N | MPL-2.0 | [S5] | OK |
| Ceres Solver (`ceres.dll`) | 23, D25, N | BSD-3-Clause | [S7] | OK, but as shipped it imports `libcholmod.dll` and `libspqr.dll` (below) [S5][S10]. **Needs our own build** without SuiteSparse |
| SuiteSparse AMD, CAMD, COLAMD, CCOLAMD, SuiteSparse_config | 23, D25, N | BSD-3-Clause | [S5] | OK |
| SuiteSparse CHOLMOD (`libcholmod.dll`, `cholmod.dll`) | 23, D25, N | Core, Check and Cholesky: LGPL-2.1+. Supernodal, MatrixOps and Modify: GPL-2.0+. The shipped DLL exports `cholmod_super_numeric`, `cholmod_rowadd` and `cholmod_ssmult`, which are GPL modules | [S5][S10] | **Not allowed**. Ceres's docs say "Ceres requires some components that are only licensed under GPL/Commercial terms" [S14]. Needs our own build |
| SuiteSparse SPQR (`libspqr.dll`, `spqr.dll`) | 23, D25, N | GPL-2.0+ | [S5][S10] | **Not allowed**. Needs our own build |
| SuiteSparse CXSparse (`libcxsparse.dll`) | 23, D25 | LGPL-2.1+ | [S7][S5] | **Not allowed**. Needs our own build |
| SuiteSparse KLU, LDL, BTF | D25 | LGPL-2.1+ | [S5] | **Not allowed**. In the dependency tree; not seen in a bundle |
| SuiteSparse UMFPACK | D25 | GPL-2.0+ | [S5] | **Not allowed**. In the dependency tree; not seen in a bundle |
| METIS, GKlib (via SuiteSparse) | D25 | Apache-2.0 | [S5] | OK |
| Clp, CoinUtils, Osi (Coin-OR, linked statically) | D25 | EPL-1.0 | [S15] | **Needs an ADR (EPL-1.0)**. Required whenever structure from motion is built (`ALICEVISION_BUILD_SFM`) [S8]; used by global SfM translation averaging |
| Eigen (headers) | all | MPL-2.0, built with `EIGEN_MPL2_ONLY` | [S7] | OK |
| Embree (`embree4.dll`) | N | Apache-2.0 | [S7] | OK |
| Expat (`libexpat.dll`) | 23, D25, N | MIT | [S7] | OK |
| FLANN, nanoflann | D25 | BSD-3-Clause, BSD-2-Clause | [S7] | OK |
| Geogram (`geogram*.dll`) | 23, D25, N | BSD-3-Clause | [S5] | OK |
| gflags, glog | 23, D25, N | BSD-3-Clause | [S7] | OK |
| OpenMesh, MeshSDFilter | D25, N | BSD-3-Clause | [S7] | OK |
| OpenEXR, Imath, Iex, IlmThread | 23, D25, N | BSD-3-Clause | [S7] | OK |
| OpenImageIO 2.5.16 | 23, D25, N | Apache-2.0 | [S5] | OK. Its `libraw`, `ffmpeg` and `freetype` features are turned on: see those rows |
| OpenColorIO 2.2, yaml-cpp, pystring | D25, N | BSD-3-Clause, MIT, BSD-3-Clause | [S5] | OK |
| OpenCV 4.10 (`opencv_*4.dll`, including the `opencv_cuda*` modules) | 23, D25, N | Apache-2.0. Built with the `contrib`, `nonfree`, `cuda` and `ffmpeg` features | [S5] | OK as a licence. **Needs our own build**: `ALICEVISION_USE_OPENCV` defaults to OFF [S8], and only `imageMasking`, `cameraCalibration` and `photometricStereo` use it [S23]. Turning it off drops ~0.8–1 GB of `opencv_cuda*` [S4][S10] and the `nonfree` algorithms |
| FFmpeg 6/7 (`avcodec`, `avformat`, `avutil`, `avdevice`, `avfilter`, `swresample`, `swscale`) | 23, D25 | LGPL-2.1+ (vcpkg build without the `gpl` feature) | [S5] | **Not allowed**. Needs our own build (OpenCV and OpenImageIO without `ffmpeg`). The nightly already has none [S10] |
| LibRaw (`raw_r.dll`, `raw.dll`) | 23, D25, N | LGPL-2.1 or CDDL-1.0 | [S5] | **Not allowed**. Needs our own build (OpenImageIO without `libraw`; loses camera RAW input, which phone JPEGs don't need) |
| GNU libiconv (`iconv-2.dll`, `charset-1.dll`) | D25 | LGPL-2.1 | [S5] | **Not allowed**. Pulled in through `libxml2[iconv]`; not seen in the 2023 or nightly bundles |
| LAPACK reference (`liblapack.dll`) | 23, D25, N | BSD-3-Clause, but compiled with MinGW gfortran: it imports `libgfortran-5.dll` and `libgcc_s_seh-1.dll` (seen in the nightly's DLL: "GCC: (Rev4, Built by MSYS2 project) 16.2.0") | [S5][S10] | **Needs our own build** (OpenBLAS's own LAPACK, or Ceres with `LAPACK=OFF`) |
| GCC runtime (`libgfortran-5.dll`, `libgcc_s_seh-1.dll`) | 23, D25, N | GPL-3.0-or-later WITH GCC-exception-3.1 | [S16][S31] | **Not allowed** without an ADR; gone with the LAPACK row |
| libquadmath (`libquadmath-0.dll`) | 23, D25, N | LGPL (GNU Library GPL v2+, `COPYING.LIB` is LGPL-2.1) | [S16] | **Not allowed**; gone with the LAPACK row |
| mingw-w64 winpthreads (`libwinpthread-1.dll`) | 23, D25, N | MIT-style (unverified: packages.msys2.org was unreachable) | — | Gone with the LAPACK row |
| OpenBLAS (`openblas.dll`) | 23, D25, N | BSD-3-Clause | [S5] | OK |
| ONNX Runtime 1.19.2 (`onnxruntime*.dll`, including `onnxruntime_providers_cuda.dll`, 515 MB) | 23, D25 | MIT | [S5] | OK as a licence, but the CUDA provider needs cuDNN (separate NVIDIA terms; whether 2025.1.0 bundles it is unverified). **Needs our own build** with `ALICEVISION_USE_ONNX=OFF` (only AI segmentation and sphere detection use it) [S8] |
| ONNX models (`fcn_resnet50.onnx`, `sphereDetection_Mask-RCNN.onnx`) | 23 | Not stated in the bundle | [S4] | **Not allowed** (item 4: unknown licence). Leave out |
| Vocabulary tree (`vlfeat_K80L3.SIFT.tree`) | 23 | Not stated in the bundle | [S4] | **Unverified**. Needed by ImageMatching's vocabulary-tree method. Leave it out and use exhaustive matching for small photo sets, or find its licence (open question) |
| `cameraSensors.db` | 23, N | Part of the AliceVision repository (MPL-2.0) | [S7] | OK |
| VLFeat (`vlsift.dll`) | 23, N | BSD-2-Clause | [S7] | OK. SIFT's US patent expired 2020-03-28 [S7] |
| libjpeg-turbo (`jpeg62.dll`, `turbojpeg.dll`) | 23, D25, N | IJG + BSD-3-Clause + Zlib | [S5] | OK (ADR: IJG) |
| libpng (`libpng16.dll`) | 23, D25, N | libpng-2.0 | [S5] | OK (ADR: libpng-2.0) |
| libtiff (`tiff.dll`) | 23, D25, N | libtiff | [S5] | OK (ADR: libtiff) |
| giflib, libwebp, sharpyuv, OpenJPEG, OpenJPH | 23, D25, N | MIT, BSD-3-Clause, BSD-3-Clause, BSD-2-Clause, BSD-2-Clause | [S5] | OK |
| Little CMS (`lcms2.dll`) | 23, D25, N | MIT | [S5] | OK |
| FreeType (`freetype.dll`) | 23, D25 | FTL or GPL-2.0 (choose one) | [S5] | OK (ADR: FTL), or leave out (OpenImageIO without `freetype`) |
| zlib, minizip, kubazip, libdeflate | 23, D25, N | Zlib, Zlib, MIT, MIT | [S5] | OK |
| bzip2 (`bz2.dll`) | 23, D25, N | bzip2-1.0.6 | [S5] | OK (ADR: bzip2-1.0.6) |
| xz / liblzma 5.6 (`liblzma.dll`) | 23, D25, N | 0BSD | [S5] | OK (ADR: 0BSD) |
| LZ4, Zstandard, Brotli | 23, D25, N | BSD-2-Clause, BSD-3-Clause (or GPL-2.0: we take BSD), MIT | [S5] | OK |
| Protocol Buffers, Abseil | 23, D25, N | BSD-3-Clause, Apache-2.0 | [S5] | OK (only needed by ONNX and OpenCV's dnn module) |
| pugixml | 23, D25, N | MIT | [S5] | OK |
| oneTBB, hwloc | 23, D25, N | Apache-2.0, BSD-3-Clause | [S5] | OK |
| LLVM OpenMP (`libomp.dll`) | N | Apache-2.0 WITH LLVM-exception (unverified: not read) | — | Check when it is added |
| Xerces-C, OpenUSD (`usd_*.dll`) | D25, N | Xerces-C: Apache-2.0 [S5]. OpenUSD: unverified | [S5] | **Needs our own build** with `ALICEVISION_USE_USD=OFF`; not needed |
| curl, OpenSSL, libxml2, libarchive, Tesseract, Leptonica, HDF5, JasPer, freeglut, SQLite, libffi, PCRE2, fmt, Draco, FlatBuffers | D25 | curl; Apache-2.0; MIT; BSD-2-Clause; Apache-2.0; BSD-2-Clause; HDF5 (BSD-like); JasPer-2.0; MIT; public domain; MIT; BSD-3-Clause; MIT; Apache-2.0; Apache-2.0 | [S5] | Only in the dependency tree (OpenCV contrib, OpenImageIO extras). Not needed: leave out |
| Python 3.7 / 3.11 (`python3*.dll`, `python/`) | 23, D25, N | PSF-2.0 | [S13] | Not needed: we run AliceVision's command-line programs, not Meshroom's Python nodes |
| Qt / PySide (Meshroom's UI) | 23, N | LGPL-3.0 | [S13] | **Not allowed**; we never ship Meshroom's UI |
| MinGit (`git/`) | N | GPL-2.0 (Git for Windows; unverified: not read) | [S10] | **Not allowed**; Meshroom-only, never shipped |
| Microsoft C++ runtime (`msvcp140*.dll`, `vcruntime140*.dll`, `concrt140.dll`, `vcomp140.dll`, `vcamp140.dll`, `vccorlib140.dll`), `dbghelp.dll` | 23, N | Microsoft redistributable terms (Visual Studio "Distributable Code"; not read here) | [S4][S10] | **Unverified**. Prefer the official VC++ Redistributable in the installer; lawyer to confirm |
| NVIDIA CUDA: `cudart64_110.dll`, `cublas64_11.dll`, `cublasLt64_11.dll`, `cufft64_10.dll`, `npp*64_11.dll` (2023.3.0). Excluded from the nightly | 23 | NVIDIA CUDA EULA | [S4][S17] | **OK under NVIDIA's EULA** (section 2); needs an ADR |

### Can AliceVision be built without each non-allowed library?
| Library | Build switch | What we lose | Source |
|---|---|---|---|
| SuiteSparse (CHOLMOD, SPQR, CXSparse) | Ceres built with `SUITESPARSE=OFF` (`EIGENSPARSE` defaults ON), and AliceVision configured with `-DALICEVISION_REQUIRE_CERES_WITH_SUITESPARSE=OFF` | Bundle adjustment falls back from SuiteSparse to Eigen's sparse Cholesky. AliceVision ranks the backends "by efficiency (SUITE_SPARSE > CX_SPARSE > EIGEN_SPARSE)", so expect slower SfM on large photo sets with the same algorithm. **The speed cost is unmeasured**: measure it on the test scans | [S8][S9][S14] |
| LAPACK with the GCC runtime | OpenBLAS with its own LAPACK, or Ceres `LAPACK=OFF` | Ceres's dense LAPACK paths (unmeasured; our solves are sparse) | [S14] |
| FFmpeg | OpenCV and OpenImageIO without the `ffmpeg` feature | Video input (camera tracking, keyframes from video). Not used: we take photos | [S5][S10] |
| LibRaw | OpenImageIO without `libraw` | Camera RAW files | [S5] |
| OpenCV (and with it `nonfree` and `opencv_cuda*`) | `ALICEVISION_USE_OPENCV=OFF` (the default in 3.3.0) | `imageMasking`, `cameraCalibration`, `photometricStereo` and the OpenCV feature types; none are in the photogrammetry pipeline | [S8][S23] |
| ONNX Runtime (and cuDNN) | `ALICEVISION_USE_ONNX=OFF` | AI segmentation (the "Object Reconstruction" template), sphere detection | [S8][S23] |
| OpenUSD, Alembic, E57 | `ALICEVISION_USE_USD=OFF`, `ALICEVISION_USE_ALEMBIC=OFF`, no `libe57format` | USD, Alembic and E57 import/export | [S8] |
| Coin-OR (Clp, CoinUtils, Osi), EPL-1.0 | None: required for SfM | — (keep it, under an ADR that allows EPL-1.0 the way MPL-2.0 is allowed) | [S8][S15] |

### Which nodes run without CUDA, and draft quality
- In AliceVision 3.3.0's node definitions, only `DepthMap` (`gpu = INTENSIVE`), `DepthMapFilter` (`NORMAL`) and `ImageSegmentation` (`INTENSIVE`) declare a GPU [S23]. Feature extraction defaults to CPU DSP-SIFT (`forceCpuExtraction` defaults to true; PopSift is the optional GPU path) [S23]. Depth-map estimation refuses to run without CUDA (`gpu::gpuSupportCUDA(2, 0)`) [S23].
- The **draft pipeline** that ships with 3.3.0 (`photogrammetryDraft.mg`) is CameraInit → FeatureExtraction → ImageMatching → FeatureMatching → StructureFromMotion → PrepareDenseScene → Meshing → MeshFiltering → Texturing, with no DepthMap or DepthMapFilter [S23]. Meshing then works from the SfM points.
- **Quality:** Meshroom's own wiki says draft meshing "is much faster than depth map but the resulting mesh is low quality, so it is still recommended that the depthmap is used ... if possible". Raising FeatureExtraction's describer density and quality "can double the mesh count" [S22]. No measured accuracy figures were found. The P1 exit criterion (1 mm on a 50 mm feature) is set for the CUDA tier only (roadmap). **The draft accuracy is unmeasured**: measure it on the test scans.

## 2. NVIDIA CUDA runtime redistribution
- **Which libraries.** Meshroom 2023.3.0 ships `cudart64_110`, `cublas64_11`, `cublasLt64_11`, `cufft64_10` and nine NPP DLLs (`nppc`, `nppial`, `nppicc`, `nppidei`, `nppif`, `nppig`, `nppim`, `nppist`, `nppitc`): 951 MB [S4]. No cuSOLVER, cuSPARSE or cuRAND was seen in it. The NPP, cuBLAS and cuFFT users are mostly OpenCV's CUDA modules [S4]; with OpenCV off (above), fewer may be needed. The build's bundle step will list them (unverified until our first build). The 2025.1.0 list is **unverified** (zip on Zenodo).
- **The licence text read.** NVIDIA ships the CUDA EULA as `License.txt` inside its own PyPI wheels. The texts in `nvidia-cuda-runtime` 13.5.37, `nvidia-cuda-runtime-cu12` 12.9.79 and `nvidia-npp` 13.2.0.93 are identical [S17]. It is headed "License Agreement for NVIDIA Software Development Kits", Release Date July 26, 2018 [S17]. The current online EULA (docs.nvidia.com) could not be read (blocked) [S18].
- **What it allows** [S17]:
  - 1.1.1: you may "distribute those portions of the SDK that are identified in this Agreement as distributable, as incorporated in object code format into a software application that meets the distribution requirements".
  - 2.6, Attachment A, lists for Windows: `cudart.dll`; `cufft.dll` and `cufftw.dll`; `cublas.dll` and `cublasLt.dll`; `nvblas.dll`; `cusparse.dll`; `cusolver.dll`; `curand.dll`; the NPP DLLs (`nppc`, `nppial`, `nppicc`, `nppicom`, `nppidei`, `nppif`, `nppig`, `nppim`, `nppist`, `nppisu`, `nppitc`, `npps`); `nvrtc.dll` and `nvrtc-builtins.dll`; `nvvm.dll`; `cupti.dll`; `nvToolsExt.dll`. `nvJitLink` and cuDNN are not in this list.
  - The **conditions (1.1.2)**:
    1. The application must have "material additional functionality".
    2. The DLLs "shall only be accessed by your application".
    3. The terms we distribute under "must be consistent with the terms of this Agreement".
    4. We must notify NVIDIA of known non-compliant distribution.
  - **Limitations (1.2):**
    - No reverse engineering.
    - No distributing the SDK "as a stand-alone product".
    - No use that would make the SDK "subject to an open source software license".
    - 1.2.6: unless agreed with NVIDIA, no use "with any system or application where the use or failure ... can reasonably be expected to threaten or result in personal injury, death, or catastrophic loss".
    - 2.1: the SDK is licensed "only for use in systems with NVIDIA GPUs".
- **Translation layers.** Press reports say the online EULA, and the one installed with CUDA 11.6 and later, forbids reverse-engineering SDK output "to target a non-NVIDIA platform". This would rule out shipping a CUDA build to run through ZLUDA on AMD [S19] (read only through web-search summaries; the EULA text itself was not reachable).
- **Verdict:** shipping the needed Attachment A DLLs, unmodified, inside the engine pack, used only by the AliceVision programs, looks allowed. These are proprietary terms, outside `permissive.txt`, so it needs an ADR. A lawyer should check four things: the MPL-2.0 engine-pack combination (1.2.5); clause 1.2.6, given that Refab drives heaters and motors, although the CUDA code only reconstructs meshes; the versioned DLL names (`cublas64_12.dll`); and the current online EULA text. The other route is the nightly's: ship no NVIDIA DLLs and ask the user to install the CUDA Toolkit [S12]. That is simpler for licences but a poor install experience.

## 3. MeshroomCL (the "other GPU" candidate)
- **Licence:** MeshroomCL's own notice is "Copyright (c) 2020-2021, Steuart Systems, LLC. All rights reserved", followed only by a warranty disclaimer. No permission to use or redistribute is granted [S20]. The repository holds the Meshroom Python UI only; the OpenCL programs (`meshroomCL_MultiviewStereoCL.exe`, `meshroomCL_StructureFromMotionCL.exe`, `meshroomCL_TexturingCL.exe`, `meshroomCL_colmap.exe`, `meshroomCL_texrecon.exe`) exist only as binaries in the release zip [S20][S21].
- **Third parties it lists:** OpenMVS (AGPL), CGAL (GPL/LGPL), Qt (LGPL-3), FreeImage, SuiteSparse, SiftGPU, PBA, Graclus and others [S20]. The v0.9.0 zip also contains `mpir.dll`, `libcholmod.dll`, `libspqr.dll`, `libgfortran-5.dll`, FFmpeg and Qt5 DLLs [S21].
- **State:** five commits; the last on 2021-10-29; tags v0.7.1 to v0.9.0; built on AliceVision of 2021 (Boost 1.75, CUDA 10.1 runtime) [S20][S21]. Windows binaries exist (v0.9.0 zip, 370 MB) [S21].
- **Quality:** not evaluated. Pointless while the licence fails.
- **Verdict: not allowed** (`docs/licensing.md` items 2–4).
- **Alternatives for AMD and Intel:**
  - **AliceVision's SYCL depth maps (develop, unreleased).** `src/aliceVision/depthMap_sycl`, added from 2025-12-26 and still changing in 2026-10, is selected with `ALICEVISION_USE_SYCL` / `ALICEVISION_DEPTHMAP_BACKEND`. It builds with AdaptiveCpp using `ACPP_TARGETS generic` ("Supports host CPU and GPUs from NVIDIA, AMD and Intel") [S24]. AdaptiveCpp is BSD-2-Clause, but on Windows only "CPU and CUDA backends [are] expected to work" [S25]. So on Windows today it would give a **CPU depth-map path**, better than draft meshing, not an AMD/Intel GPU path. It is the best candidate for both the "other GPU" and the CPU tiers once released. Re-audit then.
  - **ZLUDA** (CUDA on AMD): Meshroom's wiki points to a test build [S22]. It conflicts with NVIDIA's translation-layer terms [S19]. Not used.
  - **OpenMVS:** AGPL, never. **COLMAP** dense: needs CUDA (ADR-0032). Not an answer for AMD/Intel either.

## 4. Python: CAD and mesh wheels
Resolved for CPython 3.13 on `win_amd64` on 2026-12-03 [S27][S28]:
- `build123d==0.13.0` (which requires `cadquery-ocp-novtk>=8.0,<8.1`, so no VTK)
- `trimesh==5.2.2`, `manifold3d==3.5.5`
- `numpy==2.5.5`, `scipy==1.18.1`
- `opencv-python-headless==5.1.0.95`
- separately, `open3d==0.20.0`

### What `pip-licenses` reports, and what the checker says
`pip-licenses==5.5.5 --from=all` over the 59-package build123d/trimesh/manifold3d/NumPy/SciPy/OpenCV set gives Apache-2.0, MIT, BSD, MPL-2.0 (certifi) or PSF-2.0 (typing_extensions) for every package. **Four fail** the repository checker [S28]:
- `numpy` reports `BSD-3-Clause AND 0BSD AND MIT AND Zlib AND CC0-1.0`. 0BSD is not in `permissive.txt`.
- `pillow` reports `MIT-CMU`, which is not in `permissive.txt`.
- `ocpsvg` 0.7.0 reports `UNKNOWN`, but its wheel carries an Apache-2.0 `LICENSE` [S28].
- `asttokens` reports the free text "Apache 2.0", which the checker does not map to `Apache-2.0`.

Open3D's 57-package set fails only on `numpy` and `asttokens` [S28].

**What `pip-licenses` cannot see.** It reads package metadata only. It never sees the native libraries a wheel carries in `*.libs` folders or links in statically:
- `cadquery-ocp-novtk` is reported as plain "Apache-2.0" although it ships OCCT (LGPL-2.1), FreeImage and LibRaw (below).
- NumPy and SciPy are reported as BSD although they contain the GCC runtime.

So `workers-copyleft.txt` (match by package name) would never fire for OCCT, and the CI check passes while LGPL code ships.

### Native contents, wheel by wheel
| Wheel | Bundled native code | Licences | Source | Verdict |
|---|---|---|---|---|
| `build123d` 0.13.0 | none (pure Python). Pulls in ipython, jedi, sympy, scikit-learn, requests, ezdxf, fonttools, lib3mf and more (about 55 packages) | Apache-2.0; dependencies permissive | [S27][S28] | **OK** |
| `cadquery-ocp-novtk` 8.0.1.1.0 (48 MB) | `OCP.cp313-win_amd64.pyd` plus 71 DLLs in `cadquery_ocp_novtk.libs`, renamed by delvewheel (`TKernel-<hash>.dll` and so on). OCCT 8.0.1 (`TK*.dll`), FreeImage, LibRaw (`raw-*.dll`), FreeType, OpenEXR/Imath, libtiff, libpng, libjpeg (`jpeg8`), libwebp, OpenJPEG, OpenJPH, Lerc, zlib, zstd, libdeflate, liblzma, lcms2, MSVC runtime. **No licence files at all** in the wheel; built in a conda (micromamba) environment | OCP: Apache-2.0. OCCT: LGPL-2.1 + Open CASCADE exception 1.0. FreeImage: GPL-2/GPL-3 or FreeImage Public License. LibRaw: LGPL-2.1 or CDDL-1.0. FreeType: FTL or GPL-2.0 | [S29][S30][S5] | **Needs our own build.** `OCP.pyd` imports `TKService`, which imports `FreeImage`, which imports `raw` (LibRaw), so they load on every `import OCP` [S30]. They cannot just be deleted. delvewheel's hashed names also work against ADR-0032's condition that the user can replace OCCT with "another build of the same version" |
| `trimesh` 5.2.2 | none (pure Python); core needs only NumPy | MIT | [S27][S28] | **OK** |
| `manifold3d` 3.5.5 | one `.pyd` that statically contains oneTBB and Clipper2 (seen as strings) | Apache-2.0; oneTBB Apache-2.0; Clipper2 BSL-1.0 | [S28] | **OK** (BSL-1.0 asks for no notice in binary-only copies; an ADR still names it) |
| `lib3mf` 2.5.0 (via build123d) | `lib3mf.dll`, MSVC runtime | BSD-2-Clause | [S28] | **OK** |
| `numpy` 2.5.5, `scipy` 1.18.1 | `libscipy_openblas*.dll` (OpenBLAS + LAPACK); its notice lists the "GCC runtime library ... statically linked", "GPL-3.0-or-later WITH GCC-exception-3.1" | BSD-3-Clause, BSD-3-Clause-Open-MPI, GPL-3.0-or-later WITH GCC-exception-3.1 | [S31] | **OK only with an ADR** for the GCC Runtime Library Exception (and 0BSD for NumPy). NumPy on Windows has no build without it that we know of |
| `pillow` 13.0.0 (via build123d) | `_imaging*.pyd` with brotli, FreeType, HarfBuzz, lcms2, libavif, libjpeg-turbo, libpng, libwebp, OpenJPEG, libtiff, xz, zlib-ng; its licence file lists each, and an SBOM ships | MIT-CMU; bundled libs permissive (FreeType FTL or GPL-2.0) | [S33] | **OK** (ADR: MIT-CMU, FTL) |
| `scikit-learn` 1.9.1 (via build123d) | MSVC runtime (`vcomp140`, `msvcp140`) | BSD-3-Clause | [S28] | **OK** |
| `opencv-python-headless` 5.1.0.95 | `cv2.pyd`; `opencv_videoio_ffmpeg510_64.dll`. Its third-party file says "FFmpeg is redistributed within all opencv-python packages" under LGPL-2.1, and "Intel(R) IPP ICV library statically linked within x86 and x86_64 opencv-python packages" under the Intel Simplified Software License (binary only, no modification, no reverse engineering) | Apache-2.0, LGPL-2.1, ISSL | [S32] | **Not allowed** as published. ArUco is in the plain package (`cv2/aruco` exists in the headless wheel), so contrib is not needed. Use our own OpenCV build (`WITH_FFMPEG=OFF`, `WITH_IPP=OFF`), or detect the scale card another way (AliceVision has CCTag markers) |
| `open3d` 0.20.0 (77 MB) | `Open3D.dll` (157 MB), `tbb12.dll`, `open3d_torch_ops.dll`. Built with GUI, WebRTC, Azure Kinect and RealSense. `Open3D.dll` contains "Intel(R) Math Kernel Library" (`USE_BLAS` defaults OFF on x86, which means MKL) and Filament, WebRTC, librealsense, Embree and Qhull. Wheel licence: MIT only, no third-party notices. Its 3rdparty list names libzmq "LGPLv3 + static link exception" (the version it fetches, 4.3.5, is MPL-2.0; unverified) | MIT; MKL under ISSL; others mixed | [S26] | **Not allowed** as published; not needed (trimesh, manifold3d and SciPy cover cleanup, booleans and measurement). If ever needed: our own build with `USE_BLAS=ON`, `BUILD_GUI=OFF`, `BUILD_WEBRTC=OFF` |

### OCCT itself
OCCT 8.0.1 is "LGPL-2.1 with the Open CASCADE exception 1.0" [S29]. The exception lets object code "incorporating material from header files" (OCP's `.pyd`) be distributed "under terms of your choice, provided that you give prominent notice in supporting documentation ... that it makes use of or is based on facilities provided by the Open CASCADE Technology software" [S29]. That notice goes in the third-party notices (ADR-0032 already asks for the licence, the exception and the source location).

## 5. Windows embeddable CPython
- `www.python.org` was blocked, so the embeddable zip itself was not opened. Two stand-ins were checked: the `python` 3.13.17 package on NuGet, which Python's release managers publish from the same Windows build (unverified that it is byte-identical to the embeddable zip) [S34], and CPython's own layout script at tag v3.13.17 [S34].
- **Licence:** PSF-2.0 (allowed by ADR-0026). `LICENSE.txt` in the package also carries the texts for bzip2, libffi, OpenSSL (Apache-2.0) and Tcl/Tk [S34].
- **Bundled native code** (DLLs and the `get_externals.bat` versions) [S34]:

  | Library | Version | Licence |
  |---|---|---|
  | OpenSSL (`libcrypto-3.dll`, `libssl-3.dll`) | 3.5.9 | Apache-2.0 |
  | libffi (`libffi-8.dll`) | 3.4.4 | MIT |
  | SQLite (`sqlite3.dll`) | 3.50.4 | public domain |
  | bzip2 (in `_bz2.pyd`) | 1.0.8 | bzip2-1.0.6 |
  | xz / liblzma (in `_lzma.pyd`) | 5.2.5 | public domain for liblzma in 5.2.x (unverified: not read) |
  | zlib | 1.3.1 | Zlib |
  | mpdecimal (in `_decimal.pyd`) | 4.0.0 | BSD-2-Clause (unverified: not read) |
  | Microsoft C++ runtime (`vcruntime140.dll`, `vcruntime140_1.dll`) | — | Microsoft redistributable terms |

- **Tcl/Tk is not included:** the `embed` preset is `alias, stable, zip-lib, flat-dlls, underpth, precompile`. It does not include the separate `tcltk`, `pip`, `tests`, `idle` or `dev` options [S34].
- **Verdict: OK.** The notices file must carry the bundled-library texts (bzip2-1.0.6 needs the ADR above, like the engine pack's).

## 6. Our own builds in CI (P1-15)
Recommendations 2 and 4 are built by `.github/workflows/engine-pack.yml` from `tools/engine-pack` and `tools/ocp-wheel`. **Status: the scripts, the overlays and the licence-list checker are written and unit-tested on Linux; the first Windows run has not happened yet**, so nothing below is a measured result of a real build. The licence list each run produces (`licences.md`, uploaded with the artefact) is the record of what actually ships.

### What the builds do
- **Engine pack.** AliceVision v3.3.7 (the tag must point at `859f26de`) with vcpkg at the baseline its own `vcpkg-configuration.json` pins, `f6735d5` [S38], a `x64-windows-refab` triplet (release DLLs, dynamic CRT, `/DEIGEN_MPL2_ONLY`), and CUDA 12.9.1. The vcpkg manifest is AliceVision's minus Ceres's SuiteSparse and LAPACK (features `eigensparse` and `schur` only), OpenImageIO's FFmpeg, LibRaw, FreeType and OpenCV, and ONNX Runtime, USD, E57 and SWIG. AliceVision is configured with OpenCV algorithms, ONNX, USD, SYCL, AprilTag, LiDAR, segmentation, uncertainty and the Python binding off.
- **What ships:** 20 programs, the nodes of v3.3.7's `photogrammetry.mg` and `photogrammetryDraft.mg` (v3.3.7 splits SfM into `tracksBuilding`, `relativePoseEstimating`, `sfmBootstrapping`, `sfmExpanding`; the draft pipeline keeps `incrementalSfM`; `sfmColorizing`, `intrinsicsTransforming` and `exportImages` are new since the list in recommendation 2) plus `hardwareResources`; the DLLs their import tables reach, read from the PE files themselves; `cameraSensors.db`, `config.ocio` and `luts` (every image read loads the colour configuration); the notices. No vocabulary tree (open question 6), so image matching runs Exhaustive.
- **OCP wheel.** OCCT 8.0.1 from tag `V8_0_1` with FreeImage, FFmpeg, TBB, VTK, OpenVR, Draco, Tcl/Tk and Draw off, FreeType 2.13.3 from vcpkg without its optional compressors; OCP 8.0.1.1 from its published generated sources (`OCP_src_stubs_Windows.zip`, SHA-256 pinned) [S40] with VTK stripped as the upstream novtk variant does [S41]; pybind11 2.13.6 and fmt header-only. The wheel `cadquery-ocp-novtk 8.0.1.1.0+refab.1` holds `OCP/occt/TK*.dll` under their real names, `OCP/libs/freetype.dll` and `OCP/licenses/` (OCCT's licence and exception, a README on replacing the DLLs, OCP's Apache-2.0, pybind11, fmt, FreeType, RapidJSON).
- **The licence list** (`tools/engine-pack/licences.py`) checks every vcpkg port installed against a list a person reviewed from its `share/<port>/copyright` (`reviewed-licences.toml`, 164 ports for the engine pack), and every shipped file against its port or a file rule. GPL, LGPL, AGPL and unknown fail; the CUDA EULA passes only for Attachment A file names in the engine pack, the OCCT licence only for `OCP/occt/TK*.dll` in the wheel. Binaries are also scanned for symbols of libraries we must not ship (CHOLMOD, SPQR, LibRaw, FreeImage, FFmpeg, libgfortran, libquadmath, TetGen, HLBFGS, ONNX Runtime). One reviewed exception: `geogram.dll` holds CHOLMOD's function names as strings, because OpenNL's `nl_cholmod.c` looks them up at run time in a library it opens by name; on Windows that name is the placeholder `libcholmod.xxx`, so nothing is loaded and no CHOLMOD code is linked. The exception holds only while the DLL imports nothing named `cholmod`.
- **Checks on Windows:** every program starts from the pack with `--help` and a PATH of only the pack and System32; `aliceVision_hardwareResources` must exit 0 (it reports no CUDA device on a runner without a GPU). `import OCP` is checked with the DLL list Windows reports (no FreeImage or LibRaw; OCCT from `OCP/occt` under its real names), then build123d 0.13.0 makes a box with the wheel.

### New findings while preparing the build
1. **geogram bundles non-commercial code.** vcpkg's `geogram` port (1.9.x, used by AliceVision's meshing) builds with its defaults, which include TetGen ("non-commercial use" or AGPL), Triangle (non-commercial) and HLBFGS ("freely available for non-commercial purposes") [S39]. All three fall under docs/licensing.md item 4. The audit missed them because the official release's DLL names do not show them; `geogram.dll` in that release very likely contains them (**unverified**: the release is on zenodo.org, blocked here). The engine pack's overlay turns `GEOGRAM_WITH_TETGEN`, `_TRIANGLE`, `_HLBFGS` and `_LUA` off; AliceVision's meshing uses geogram's own Delaunay ("BDEL"), not TetGen.
2. **vcpkg's `lapack` is MinGW Fortran on Windows.** It resolves to `lapack-reference` built with `vcpkg-gfortran`, which ships `libgfortran` (GCC runtime) and `libquadmath` (LGPL-2.1) [S38]: the same problem the audit found in the official release. The overlay provides LAPACK from OpenBLAS 0.3.x's C translation (`C_LAPACK=ON`) [S42]. Netlib LAPACK's licence (SPDX `BSD-3-Clause-Open-MPI`) is a BSD-3-Clause variant no ADR names yet; the checker allows it, pending confirmation.
3. **OpenCV is still built,** because CCTag needs it: OpenCV 4.11 core through AliceVision's overlay port, no default features (no contrib, nonfree, CUDA, dnn, FFmpeg or IPP), Apache-2.0. `ALICEVISION_USE_OPENCV` stays off.
4. **The official `cadquery-ocp-novtk` wheel** was re-read with the new PE reader: `TKService` imports `FreeImage` and `OCP.pyd` imports all 47 hash-named `TK*` DLLs [S30], as section 4 says.

### What to look for in the first run
- `engine-deps`: vcpkg may refuse the `clp 1.17.6#1`, `osi 0.108.6#1` and `coinutils 2.11.4#1` overrides (AliceVision's own CMake ports, not in the baseline); the patched `openblas` or `geogram` portfile may not build; the `cuda` port needs the toolkit found (Jimver's network install of 12.9.1 is unverified here: `developer.download.nvidia.com` was blocked). A cut-off run is fine: the binary cache is saved and the next run continues.
- `engine-pack`: nvcc 12.9 may reject the newest Visual Studio on `windows-latest` (AliceVision's own CI uses `windows-2022` with CUDA 12.8); the licence list will name any port the reviewed list misses (vcpkg pulls host tools we did not predict) and any DLL with no rule; the `EULA.txt` path under `CUDA_PATH` after a network install is unverified (the first full run showed it is absent: `engine-pack.yml` now takes the EULA from NVIDIA's `cuda_cudart` redistributable archive for the same CUDA version, its SHA-256 checked against NVIDIA's `redistrib_<version>.json`, where it is the archive's `LICENSE` file).
- `ocp-wheel`: OCCT's vcpkg mode with manifest mode off (`BUILD_USE_VCPKG=ON`, `VCPKG_INSTALLED_DIR`) and the `lib/cmake/opencascade` path of the Unix layout are read from OCCT's CMake files [S43] but not run; the module tree uses upstream's `from ..OCP.<module> import *` scheme.

## Recommendation
1. **Do not ship the official AliceVision release.** Neither 2025.1.0 nor a nightly. It carries GPL code (CHOLMOD's GPL modules and SPQR, linked by Ceres), LGPL code (CXSparse, FFmpeg, LibRaw, libquadmath), the GCC runtime and unlicensed ONNX models.
2. **Build our own engine pack in CI** from the AliceVision 3.3.x release tag (latest v3.3.7) [S37], with vcpkg `x64-windows-release` (the build AliceVision documents) [S6]:
   - Ceres with `SUITESPARSE=OFF`, `EIGENSPARSE=ON`, and LAPACK from OpenBLAS or off (no MinGW gfortran).
   - AliceVision with `-DALICEVISION_REQUIRE_CERES_WITH_SUITESPARSE=OFF -DALICEVISION_USE_OPENCV=ON -DALICEVISION_USE_OPENCV_CONTRIB=OFF -DALICEVISION_USE_ONNX=OFF -DALICEVISION_USE_USD=OFF`. Alembic and E57 off unless wanted. CCTag and PopSift on (MPL-2.0); CUDA on. (OpenCV on since the first full Windows run: v3.3.7 refuses CCTag without it; ADR-0052. AliceVision then asks for OpenCV's `optflow`, a contrib module, so OpenCV is built with `contrib` alone, from the vcpkg registry's 4.11.0#9 port where HDF5 and Tesseract are separate features left off; ADR-0054. `opencv_contrib` is Apache-2.0.)
   - OpenImageIO without `ffmpeg`, `libraw`, `freetype` and `opencv`.
   - Ship only the command-line programs our pipelines run: `cameraInit`, `featureExtraction`, `imageMatching`, `featureMatching`, `incrementalSfM` / `sfmBootstrapping` / `sfmExpanding`, `sfmTransform`, `prepareDenseScene`, `depthMapEstimation`, `depthMapFiltering`, `meshing`, `meshFiltering`, `texturing` and `hardwareResources` (all present in the nightly [S10]). Add the `cameraSensors.db` and the DLLs they import. No Meshroom, Qt, Python, git or ONNX models.
   - Generate the list of DLLs and licences from the build (vcpkg's `share/*/copyright`) and fail the build on any GPL/LGPL/unknown entry.
   - Ship the CUDA DLLs the build imports from Attachment A only, unmodified.

   Cost: a Windows CI job that builds the vcpkg dependencies from source (AliceVision's own prebuilt archives contain SuiteSparse and FFmpeg, so they cannot be reused as is). Build time is unmeasured; plan hours, cached. Feature cost: slower bundle adjustment (unmeasured), and no video, RAW, OpenCV-based nodes or AI segmentation, none of which the pipeline uses.
3. **One ADR for the engine pack and the workers' native code** (Refab's orchestrator writes it; outside this package):
   - Add the notice-only licences BSL-1.0, IJG, libpng-2.0, libtiff, bzip2-1.0.6, 0BSD, FTL and MIT-CMU.
   - Allow EPL-1.0 like MPL-2.0 (file-level; Coin-OR, unmodified).
   - Accept the GCC Runtime Library Exception (GPL-3.0-or-later WITH GCC-exception-3.1) for compiler runtime code inside NumPy and SciPy.
   - Accept NVIDIA's CUDA EULA Attachment A DLLs inside the engine pack only.
   - Name the Microsoft C++ runtime.
4. **CAD worker: build our own OCP wheel.** Build `cadquery-ocp-novtk` 8.0.x from source, with OCCT built `USE_FREEIMAGE=OFF` (no FreeImage, so no LibRaw), OCCT DLLs under their real names in their own folder (ADR-0032's "replaceable"), and the licence files included. Keep `build123d` 0.13.0 from PyPI.
5. **Mesh worker:** trimesh + manifold3d + NumPy/SciPy. **Do not use Open3D.** Do not use `opencv-python` as published. If ArUco is needed, build OpenCV without FFmpeg and IPP, or use AliceVision's CCTag markers in the engine pack.
6. **Python runtime:** the Windows embeddable CPython 3.13, pinned, with its notices.
7. **Other GPU tier:** **MeshroomCL is out.** Keep AMD/Intel on the CPU tier. Re-audit when AliceVision releases its SYCL depth maps: an AdaptiveCpp CPU build would also improve the CPU tier.
8. **Licence check gap** (outside this package; for the orchestrator): `pip-licenses` cannot see native libraries. CI needs a second check that lists every DLL/`.pyd` in the workers' environment and the engine pack and maps it to a reviewed licence.

## Open questions for the lawyer (M4)
1. **CUDA EULA:**
   - Does shipping Attachment A DLLs inside an optional, MPL-2.0 engine pack, launched by an MIT application, meet 1.1.2 ("only accessed by your application"; "consistent" distribution terms) and 1.2.5 (no open-source licence on the SDK)?
   - Does 1.2.6 (no use where failure could cause personal injury) touch a product that also drives 3D printers, when CUDA only reconstructs meshes?
   - Is the 2018 EULA text in NVIDIA's wheels [S17] still the one that applies, or the current online version [S18]?
   - Do the versioned file names (`cublas64_12.dll`) fall under Attachment A's unversioned names?
2. **OCCT under the Open CASCADE exception:** is a notice in the third-party notices file and the installer "prominent notice in supporting documentation"? Is shipping our own OCP build, with OCCT DLLs replaceable in their own folder, enough for LGPL-2.1 §6?
3. **EPL-1.0 (Coin-OR)**, unmodified and linked statically into MPL-2.0 AliceVision DLLs: any obligation beyond offering the source and keeping notices?
4. **GCC Runtime Library Exception** for the GCC runtime inside NumPy and SciPy: is it safe to treat it like a permissive licence for our install?
5. **Microsoft C++ runtime** and `dbghelp.dll`: loose DLLs, or only the VC++ Redistributable installer?
6. **AliceVision's vocabulary tree** (`vlfeat_K80L3.SIFT.tree`): what licence, if any, covers it?
7. **SIFT and other patents:** VLFeat's SIFT patent expired in 2020 [S7]. Is anything else in the pipeline patent-encumbered (OpenCV's `nonfree` is excluded by the recommended build)?

## Sources
All read on 2026-12-03.
- [S1] Meshroom 2025.1.0 release page, https://github.com/alicevision/Meshroom/releases/tag/v2025.1.0 (assets on Zenodo; "built with CUDA-12 ... compute capability >= 5.0").
- [S2] Meshroom releases list, https://github.com/alicevision/Meshroom/releases (2025.1.0 is "Latest"; the 2026-12-02 nightly; v2025.1.8 page shows no binaries).
- [S3] Zenodo record 16887472, https://zenodo.org/records/16887472. Blocked in this session; not read.
- [S4] Meshroom 2023.3.0 Windows zip, https://github.com/alicevision/Meshroom/releases/download/v2023.3.0/Meshroom-2023.3.0-win64.zip. Central directory read by range request: 1,487,618,800 bytes, 2,922 entries, including `aliceVision/share/aliceVision/COPYING.md` and the ONNX models.
- [S5] AliceVision dependency archive, https://github.com/alicevision/vcpkg/releases/download/2025.07.08/aliceVisionDeps-2025.07.08.zip. Central directory (25,053 entries), `installed/vcpkg/status`, every `installed/x64-windows-release/share/*/copyright`, and `bin/libcholmod.dll`, `bin/ceres.dll` and `bin/libspqr.dll` (exports and imports) read by range request.
- [S6] AliceVision v3.3.0 `INSTALL.md`, https://github.com/alicevision/AliceVision/blob/v3.3.0/INSTALL.md (dependency list; deps archive "built with CUDA 12.5.0").
- [S7] AliceVision `COPYING.md`, https://github.com/alicevision/AliceVision/blob/develop/COPYING.md (develop at d6f887e; the same file ships in the 2023.3.0 and nightly bundles).
- [S8] AliceVision v3.3.0 `src/CMakeLists.txt`, https://github.com/alicevision/AliceVision/blob/v3.3.0/src/CMakeLists.txt (`ALICEVISION_USE_*` options and defaults, `ALICEVISION_REQUIRE_CERES_WITH_SUITESPARSE`, Coin-OR required for SfM, CUDA CC list).
- [S9] AliceVision v3.3.0 `src/aliceVision/sfm/bundle/BundleAdjustmentCeres.cpp`, https://github.com/alicevision/AliceVision/blob/v3.3.0/src/aliceVision/sfm/bundle/BundleAdjustmentCeres.cpp (sparse backend order).
- [S10] Meshroom nightly, https://github.com/alicevision/Meshroom/releases/download/nightly/Meshroom-2026.12.02-2587c56-windows-full.zip. Central directory (640,487,200 bytes, 10,727 entries), and `aliceVision/bin/{cholmod,ceres,spqr,liblapack,openblas}.dll` read by range request.
- [S11] Meshroom `NIGHTLY.md`, https://github.com/alicevision/Meshroom/blob/develop/NIGHTLY.md (develop at 2587c56).
- [S12] AliceVision `src/cmake/MakeBundle.cmake`, https://github.com/alicevision/AliceVision/blob/develop/src/cmake/MakeBundle.cmake (develop at d6f887e; CUDA DLL exclusion).
- [S13] Meshroom `COPYING.md`, https://github.com/alicevision/Meshroom/blob/develop/COPYING.md (Qt/PySide LGPL-3.0, Python PSF).
- [S14] Ceres Solver 2.2.0 installation docs, https://github.com/ceres-solver/ceres-solver/blob/2.2.0/docs/source/installation.rst (`SUITESPARSE`, `EIGENSPARSE`, `LAPACK` options; "Ceres requires some components that are only licensed under GPL/Commercial terms").
- [S15] Coin-OR licences: https://github.com/coin-or/Clp/blob/releases/1.17.6/Clp/LICENSE, https://github.com/coin-or/CoinUtils/blob/releases/2.11.4/CoinUtils/LICENSE, https://github.com/coin-or/Osi/blob/releases/0.108.6/Osi/LICENSE (all "Eclipse Public License - v 1.0"; the versions in [S5]).
- [S16] GCC sources, https://github.com/gcc-mirror/gcc (master at aa5397d): `libquadmath/COPYING.LIB` (LGPL-2.1), `libquadmath/quadmath.h` (GNU Library GPL v2+), `libgfortran/runtime/main.c` (GPL with the GCC Runtime Library Exception).
- [S17] CUDA EULA as shipped by NVIDIA in `nvidia_cuda_runtime-13.5.37-py3-none-win_amd64.whl` (`.dist-info/licenses/License.txt`), https://files.pythonhosted.org/packages/35/99/e07dd9565d2e0317c1a62ff39ae9fc0542c048f74bcfc777c8be97710347/nvidia_cuda_runtime-13.5.37-py3-none-win_amd64.whl. Byte-identical to the file in `nvidia_cuda_runtime_cu12-12.9.79` and `nvidia_npp-13.2.0.93` (https://pypi.org/project/nvidia-npp/).
- [S18] NVIDIA CUDA EULA online, https://docs.nvidia.com/cuda/eula/index.html. Blocked in this session; not read.
- [S19] Web search on the translation-layer clause; result summaries only, article not opened: Tom's Hardware, https://www.tomshardware.com/pc-components/gpus/nvidia-bans-using-translation-layers-for-cuda-software-to-run-on-other-chips-new-restriction-apparently-targets-zluda-and-some-chinese-gpu-makers.
- [S20] MeshroomCL repository, https://github.com/openphotogrammetry/meshroomcl (HEAD 01385f8, 2021-10-29): `README.md`, `COPYING.md`, `git log`, tags.
- [S21] MeshroomCL v0.9.0, https://github.com/openphotogrammetry/meshroomcl/releases/download/v0.9.0/MeshroomCL-0.9.0-win64.zip. Central directory read by range request (370,020,108 bytes, 2,711 entries).
- [S22] Meshroom wiki (630f5e2): https://github.com/alicevision/meshroom/wiki/Draft-Meshing, https://github.com/alicevision/meshroom/wiki/GPU-recommendation, https://github.com/alicevision/meshroom/wiki/Error:-This-program-needs-a-CUDA-Enabled-GPU.
- [S23] AliceVision v3.3.0 node definitions and pipelines, https://github.com/alicevision/AliceVision/tree/v3.3.0/meshroom (`aliceVision/DepthMap.py`, `DepthMapFilter.py`, `ImageSegmentation.py`, `FeatureExtraction.py`, `photogrammetryDraft.mg`, `photogrammetry.mg`, `photogrammetryObject.mg`), `src/software/pipeline/CMakeLists.txt` and `main_depthMapEstimation.cpp`.
- [S24] AliceVision develop, `src/aliceVision/depthMap_sycl` and the SYCL section of `src/CMakeLists.txt`, https://github.com/alicevision/AliceVision/tree/develop/src/aliceVision/depthMap_sycl (d6f887e; first commit ae547d86a, 2025-12-26).
- [S25] AdaptiveCpp, https://github.com/AdaptiveCpp/AdaptiveCpp (5bb4b6b): `LICENSE` (BSD-2-Clause), `doc/installing.md` (Windows: CPU and CUDA backends).
- [S26] Open3D v0.20.0: https://github.com/isl-org/Open3D/blob/v0.20.0/3rdparty/README.md, `CMakeLists.txt` (`USE_BLAS`, `WITH_IPP`, `BUILD_WEBRTC`), `3rdparty/zeromq/zeromq_build.cmake`; and the installed `open3d-0.20.0-cp313-cp313-win_amd64.whl` (`_build_config.py`, `Open3D.dll` strings and imports, `LICENSE.txt`).
- [S27] PyPI JSON API, https://pypi.org/pypi/<name>/json, for build123d, cadquery-ocp, cadquery-ocp-novtk, ocp-gordon, trimesh, manifold3d, open3d, numpy, scipy, opencv-python(-headless), opencv-contrib-python(-headless), pip-licenses, nvidia-* (versions, licence fields, Windows wheels).
- [S28] Local inspection of those wheels, installed for `x86_64-pc-windows-msvc` / CPython 3.13 with uv 0.11. `pip-licenses==5.5.5 --format=json --from=all`, then `check_licenses.py python` from this repository.
- [S29] OCCT V8_0_1, https://github.com/Open-Cascade-SAS/OCCT/blob/V8_0_1/OCCT_LGPL_EXCEPTION.txt and `LICENSE_LGPL_21.txt`; the version string `8.0.1` in the wheel's `TKernel` DLL.
- [S30] `cadquery_ocp_novtk-8.0.1.1.0-cp313-cp313-win_amd64.whl`, https://files.pythonhosted.org/packages/b7/e8/5ddcb4b0633eccd81bda22e9a30d5eaa668088fdcfa65bbd6bc9f501bb1f/cadquery_ocp_novtk-8.0.1.1.0-cp313-cp313-win_amd64.whl: `.libs` listing, `DELVEWHEEL`, imports of `OCP.pyd`, `TKService`, `FreeImage`.
- [S31] `numpy-2.5.5.dist-info/licenses/LICENSE.txt` and `scipy-1.18.1.dist-info/LICENSE.txt` from their `cp313-win_amd64` wheels (bundled OpenBLAS, LAPACK and GCC runtime sections).
- [S32] `opencv_python_headless-5.1.0.95-cp37-abi3-win_amd64.whl`, `cv2/LICENSE-3RD-PARTY.txt` and `cv2/` listing.
- [S33] `pillow-13.0.0` wheel, `licenses/LICENSE` and `sboms/pillow-13.0.0.cdx.json`.
- [S34] CPython for Windows: NuGet `python` 3.13.17, https://api.nuget.org/v3-flatcontainer/python/3.13.17/python.3.13.17.nupkg (central directory and `tools/LICENSE.txt` read by range request); CPython v3.13.17 `PC/layout/support/options.py` and `PCbuild/get_externals.bat`, https://github.com/python/cpython/tree/v3.13.17. `https://www.python.org/ftp/python/` was blocked in this session.
- [S37] Release tags via `git ls-remote --tags`: https://github.com/alicevision/AliceVision (latest v3.3.7), https://github.com/alicevision/meshroom (latest v2025.1.8).
- [S38] microsoft/vcpkg at f6735d5aa1537081e8d425372ea7e585b0ad65e8 (2026-03-09), the baseline in AliceVision v3.3.7's `vcpkg-configuration.json`: `ports/lapack`, `ports/lapack-reference`, `ports/vcpkg-gfortran`, `ports/openblas`, `ports/geogram`, `ports/freetype`, `ports/fmt`, `ports/rapidjson`, and the `copyright` sources of every port in the engine pack's closure.
- [S39] geogram 1.9.x as fetched by that `geogram` port: `doc/devkit/license.dox` and `src/lib/third_party` (TetGen, Triangle, HLBFGS, LM6, rply, amgcl, Shewchuk's predicates).
- [S40] CadQuery/OCP release 8.0.1.1, https://github.com/CadQuery/OCP/releases/download/8.0.1.1/OCP_src_stubs_Windows.zip (SHA-256 8dffbda3...00db) and `LICENSE` at tag 8.0.1.1 (Apache-2.0).
- [S41] CadQuery/ocp-build-system (Apache-2.0), branch for OCP 8.0.1: `.github/actions/build-occt-sdk`, `build-ocp`, `pypi/ocp-tree.py`, `patches/no-vtk.patch`. Read for what to configure; no code copied.
- [S42] OpenBLAS 0.3.29 `CMakeLists.txt` (`C_LAPACK`, `BUILD_WITHOUT_LAPACK`) and `lapack-netlib/LICENSE`, as fetched by the vcpkg `openblas` port at [S38].
- [S43] OCCT V8_0_1 `CMakeLists.txt`, `adm/cmake/freetype.cmake`, `adm/cmake/rapidjson.cmake`, https://github.com/Open-Cascade-SAS/OCCT/tree/V8_0_1.
- [S44] AliceVision v3.3.7 (859f26de), https://github.com/alicevision/AliceVision/tree/v3.3.7: `vcpkg.json`, `vcpkg-configuration.json`, `vcpkg/overlay_ports`, `CMakeLists.txt`, `src/CMakeLists.txt`, `.github/workflows/build-windows.yml`, `meshroom/aliceVision/*.py` and the `.mg` pipelines.
