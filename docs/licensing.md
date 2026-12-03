# Licensing and dependency policy

Refab is open source under the **MIT licence** (`LICENSE`, ADR-0030). This doc records which licences are safe for the dependencies we ship, and the status of each planned dependency. The rules below keep everything we ship compatible with distributing Refab under MIT. It is a working engineering record, **not legal advice**; get a lawyer's review before launch.

## Where code runs matters
Refab is local only (ADR-0028). Everything we ship runs on the user's own devices, so **everything we ship is distributed**:

| What we ship | Where it runs | Distributed? |
|---|---|---|
| Windows install: the tray app and bridge (`apps/bridge`) and the server (`services/api`) | The user's PC | **Yes** |
| Windows install: the Python workers (`services/workers`), their Python runtime, and the optional photogrammetry engine pack (ADR-0031, ADR-0032) | The user's PC | **Yes** |
| Mobile app (`apps/mobile`, Play Store) | The user's phone | **Yes** |

So the rules are the same everywhere: nothing GPL, LGPL or AGPL in anything we ship, server included. The one exception is Open CASCADE (LGPL-2.1), under the conditions of ADR-0032. Permissive licences (MIT, Apache-2.0, BSD) and file-level copyleft (MPL-2.0) are fine. The earlier exceptions for code that only ran on our own servers no longer apply: there are no Refab servers.

Software the user installed themselves is not ours to ship. Refab may call a slicer the user installed (OrcaSlicer or PrusaSlicer), unmodified, as a separate process, through its command line. Refab never bundles it, downloads it or links to its code.

## Policy
1. **Allowed anywhere:** MIT, BSD-2/3, Apache-2.0, ISC, Zlib, MPL-2.0 (keep any changes to MPL files public), Unicode-3.0 and Unicode-DFS-2016 (Unicode data tables), CC0-1.0, Unlicense, PSF-2.0 and Python-2.0 (ADR-0026). This is the list in `.github/license-allowlists/permissive.txt`, which item 6 checks. Public-domain code (SQLite) is allowed too.
2. **Never shipped:** LGPL, GPL. Not in the Windows install and not in the app. **One exception:** Open CASCADE (OCCT, LGPL-2.1 with the Open CASCADE exception), the CAD kernel under build123d, shipped unmodified as its own replaceable dynamic libraries, loaded only by the Python CAD worker, with its licence and source location in the notices (ADR-0032). Any other LGPL library needs its own ADR. ADR-0034 names the other licences allowed in native code inside the Windows install (notice-only licences, EPL-1.0 like MPL-2.0, the GCC runtime under its exception, NVIDIA's CUDA Attachment A libraries in the engine pack, the Microsoft C++ runtime).
3. **Never shipped, never linked:** AGPL. The only AGPL software Refab touches is a slicer the user installed themselves, called unmodified through its command line as a separate process (see above). Refab never modifies, bundles or downloads it.
4. **Never:** non-commercial licences (e.g. CC-BY-NC), "source-available" licences that forbid competing services, unknown licences.
5. **Third-party APIs** need written terms that allow this use, including any later paid offering. This includes the model API the Assistant calls with the user's own key.
6. CI checks licences on every push and PR (`just licenses`, the `licenses` job in `.github/workflows/ci.yml`). The allow-list is `.github/license-allowlists/permissive.txt`: the SPDX ids MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, MPL-2.0, Unicode-3.0, Unicode-DFS-2016, CC0-1.0 and Unlicense. Licences are read as SPDX expressions (`A OR B` passes if either side is allowed); anything else, including an unknown licence, fails.
   - **Rust** (whole workspace: the bridge and the server): `cargo-deny` (`cargo deny check licenses bans sources`, config in `deny.toml`). `deny.toml`'s allow-list must equal `permissive.txt`; the check fails if they differ.
   - **npm** (`apps/mobile`, `apps/bridge/ui`, dependencies and dev dependencies): `pnpm licenses list --json`, checked against `permissive.txt` by `.github/license-allowlists/check_licenses.py`.
     - **Build-only tools.** Expo and React Native depend on build tools: Metro, Babel, the Expo CLI and its config plugins. These run on the developer's machine or in CI and never ship in the app. A few of them carry a licence outside `permissive.txt`. Such a package is allowed only by name, in `.github/license-allowlists/npm-build-only.txt`. Each line gives the package, its licence, and why it is build-only. The listed package may carry only that licence. The list may name only BlueOak-1.0.0, CC-BY-4.0, 0BSD, Unlicense or Python-2.0, never GPL, LGPL, AGPL or an unknown licence. A package goes on the list only after a check that Metro does not bundle it: `pnpm --filter @refab/mobile bundle-modules` lists every module in the app's JS bundle and fails if a listed package is in it. A build-only package that turns out to ship needs an ADR.
   - **Python** (`services/workers`): `pip-licenses` over the uv environment, checked by the same script against `permissive.txt`; GPL never; LGPL only for a package named in `.github/license-allowlists/workers-copyleft.txt`, which may name only Open CASCADE's packages (item 2); AGPL never. The workers ship in v1 (ADR-0031). The photogrammetry engine pack is our own build, and every native file (DLL, `.pyd`) in the workers and the engine pack is checked against a reviewed list, because `pip-licenses` cannot see them (ADR-0034).

   A new dependency outside the policy needs an ADR.
7. Ship a third-party notices file with the Windows install and the mobile app.

## Planned dependencies
| Dependency | Use | License | Where | Status |
|---|---|---|---|---|
| React Native, Expo | Mobile app | MIT | App | OK |
| Tauri | Tray app shell | MIT / Apache-2.0 | Windows install | OK |
| serialport-rs | USB serial | MPL-2.0 (docs.rs) | Bridge | OK. Publish any changes to its files. |
| MCP Rust SDK (`rmcp`) | Local MCP server | Verify (official SDKs are MIT/Apache) | Server | Verify before adopting |
| axum, tokio, sqlx, serde, schemars | Rust core | MIT / Apache-2.0 | Server + bridge | OK (verify versions) |
| SQLite | The server's database (ADR-0028) | Public domain | Server | Allowed. Its Rust bindings (e.g. sqlx's SQLite driver, `libsqlite3-sys`) are checked against this policy by the package that adds them. |
| OrcaSlicer | Slicing | **AGPL-3.0** | Only the user's own install; never bundled or downloaded by us | Called unmodified through its command line, as a separate process. Profiles are data; check their licence before shipping any. Legal check before launch that calling it does not make Refab a distributor. |
| PrusaSlicer | Slicing | **AGPL-3.0** | Only the user's own install; never bundled or downloaded by us | Same as OrcaSlicer. |
| build123d 0.13.0 | CAD worker (ADR-0032) | Apache-2.0 | Windows install (workers) | OK (pure Python). Pulls in about 55 packages; the checker flags `pillow` (MIT-CMU), `asttokens` ("Apache 2.0" text) and `ocpsvg` (metadata UNKNOWN, file Apache-2.0). See the [P1 audit](research/photos-to-cad-licences.md). |
| CadQuery's OCP bindings (`cadquery-ocp-novtk` 8.0.1.1.0) | CAD worker, under build123d | Apache-2.0 (OCP); bundles OCCT, FreeImage, LibRaw, FreeType and image libraries | Windows install (workers) | **Needs our own build.** The PyPI wheel bundles FreeImage (GPL or FIPL) and LibRaw (LGPL-2.1 or CDDL-1.0), which load on `import OCP`, puts OCCT under hash-renamed DLL names, and carries no licence files; `pip-licenses` reports only "Apache-2.0". Build it with OCCT `USE_FREEIMAGE=OFF`, real DLL names and the notices. See the [P1 audit](research/photos-to-cad-licences.md). |
| Open CASCADE (OCCT) 8.0.1 | CAD kernel under build123d | LGPL-2.1 + Open CASCADE exception 1.0 | Windows install (workers), as its own DLLs | **Allowed by ADR-0032 only:** unmodified, replaceable dynamic libraries, loaded only by the CAD worker; licence, exception and source location in the notices. The exception asks for "prominent notice in supporting documentation". Our own OCP build keeps the DLL names replaceable. See the [P1 audit](research/photos-to-cad-licences.md). |
| trimesh 5.2.2 | Mesh cleanup, repair, scale, measurement | MIT | Windows install (workers) | OK (pure Python). |
| manifold3d 3.5.5 | Mesh booleans | Apache-2.0; statically includes oneTBB (Apache-2.0) and Clipper2 (BSL-1.0) | Windows install (workers) | OK; BSL-1.0 to be named by a new ADR for native code (not written yet; see the [P1 audit](research/photos-to-cad-licences.md) recommendation). |
| NumPy 2.5.5, SciPy 1.18.1 | Arrays, geometry, fitting | BSD-3-Clause; NumPy also 0BSD, MIT, Zlib, CC0-1.0. Their OpenBLAS DLL statically contains the GCC runtime: GPL-3.0-or-later WITH GCC-exception-3.1 | Windows install (workers) | **Needs an ADR** for the GCC Runtime Library Exception and 0BSD (the checker fails NumPy on 0BSD today). `pip-licenses` does not see the GCC runtime. See the [P1 audit](research/photos-to-cad-licences.md). |
| Open3D 0.20.0 | (Mesh processing) | MIT; statically links Intel MKL (ISSL), WebRTC, Filament, librealsense; no third-party notices in the wheel | — | **Not used.** trimesh, manifold3d and SciPy cover the need. |
| opencv-python(-headless) 5.1.0.95 | (Scale-card markers, ArUco) | Apache-2.0; ships FFmpeg (LGPL-2.1) as a DLL and links Intel IPP (ISSL) statically | — | **Not used as published.** ArUco is in the plain package. If needed, our own build without FFmpeg and IPP, or AliceVision's CCTag markers. |
| PyMeshLab, pymeshfix / MeshFix | Mesh cleanup, watertight repair | **GPL** | — | **Not used** (item 2). |
| AliceVision (Meshroom's engine) 3.3.x | Photogrammetry (ADR-0032) | MPL-2.0; bundles many libraries | Windows install, optional engine pack | **Needs our own build.** The official release ships GPL (SuiteSparse CHOLMOD modules and SPQR, through Ceres), LGPL (CXSparse, FFmpeg, LibRaw, libquadmath), the GCC runtime and ONNX models with no stated licence. Build from the v3.3.x tag with Ceres without SuiteSparse and OpenCV, ONNX, USD, FFmpeg and LibRaw off. Coin-OR (Clp, CoinUtils, Osi; EPL-1.0) is required for SfM and needs an ADR, as do the notice-only licences (BSL-1.0, IJG, libpng-2.0, libtiff, bzip2-1.0.6, 0BSD, FTL). See the [P1 audit](research/photos-to-cad-licences.md). |
| NVIDIA CUDA runtime libraries (cudart, cuBLAS, cuFFT, NPP and others in the EULA's Attachment A) | GPU depth maps in the engine pack | NVIDIA CUDA EULA (proprietary; redistribution allowed for Attachment A files, with conditions) | Windows install, inside the optional engine pack only | **Needs an ADR and the M4 legal review** (EULA 1.1.2, 1.2.5 and 1.2.6). Ship only the Attachment A files the build imports, unmodified. See the [P1 audit](research/photos-to-cad-licences.md). |
| NVIDIA driver (`nvml.dll`), `nvml-wrapper` 0.13.0 | GPU detection for the CUDA tier | Driver: NVIDIA's, installed by the user, not shipped. Crate: MIT OR Apache-2.0 (dependencies MIT/Apache-2.0, ISC) | Server (dynamic load at run time) | OK. Pin when added. See [GPU tiers](research/gpu-tiers.md). |
| `windows` crate 0.62.2 (`Win32_Graphics_Dxgi`) | Listing graphics adapters (DXGI) | MIT OR Apache-2.0 | Server | OK (already in `Cargo.lock`). See [GPU tiers](research/gpu-tiers.md). |
| MeshroomCL | OpenCL depth maps for AMD/Intel GPUs | No licence grant ("All rights reserved"); closed-source OpenCL programs; bundles AGPL (OpenMVS) and GPL parts | — | **Not allowed** (items 2–4). No commits since 2021-10-29. AMD/Intel run the CPU tier. AliceVision's SYCL depth maps (develop, unreleased; AdaptiveCpp, BSD-2-Clause) are the candidate to re-audit. See the [P1 audit](research/photos-to-cad-licences.md). |
| COLMAP | Alternative photogrammetry | BSD (GPL parts optional) | Not used | Fallback option only; never with its GPL parts. |
| OpenMVS | Dense mesh | **AGPL** | — | Never (item 3). |
| Windows embeddable CPython 3.13 | The workers' runtime | PSF-2.0; bundles OpenSSL (Apache-2.0), libffi (MIT), SQLite (public domain), bzip2, xz, zlib, mpdecimal; no Tcl/Tk | Windows install (workers) | OK (ADR-0026). Carry the bundled libraries' notices; bzip2-1.0.6 needs that same new ADR. See the [P1 audit](research/photos-to-cad-licences.md). |
| cadrille, CADReasoner (scan-to-CAD models) | Possible helpers | Unknown | Not used | Check code and model-weight licences before any use; research weights are often non-commercial. |
| KIRI Engine API | Photos → mesh | Commercial API, pay-as-you-go | Not used (photos stay on the PC, ADR-0031) | — |
| OctoPrint, Moonraker, PrusaLink, Bambu firmware | Printers we talk to | Various | Not bundled | We only call their network APIs: no license obligation. Don't bundle their code. |
| Kiln, Obico | Reference only | AGPL | — | **Do not copy code.** Study behavior and docs only. |
| Anthropic API | The Refab Assistant, on the user's own key | Commercial terms | Called from the server on the PC | Review the commercial terms for use inside a paid product, with the user's own key. |

## Trademarks
Use brand names (Prusa, Bambu Lab, Creality, OctoPrint, Klipper) only to describe compatibility ("works with…"). Don't use them in the product name, logo or ads in a way that suggests endorsement.
