# Photos → CAD: compute tiers and GPU detection on Windows (P1-02)

ADR-0032 says the server picks the photogrammetry tier from GPU detection: "the server lists the graphics adapters (DXGI) and, for NVIDIA, the driver's CUDA version and the GPU's compute capability". This note says how to do that from Rust on Windows, which crates and system APIs it needs and under which licences, and what each tier requires of the machine. The licence findings for the engine itself are in [photos-to-cad-licences.md](photos-to-cad-licences.md).

This is engineering research, not legal advice. Every claim cites a source from the list at the end (`[G1]` and so on), with its URL and the date it was read. Nothing here was run on a Windows PC with a GPU: the detection steps are **unverified on hardware** until P1's implementation tests them.

Hosts the session could not reach: `docs.nvidia.com` (the NVML and CUDA compatibility docs) and `docs.rs`. Microsoft's DXGI pages on `learn.microsoft.com` were not read; the DXGI types and constants come from the `windows` crate's generated bindings. Crate APIs were read from the crate sources themselves.

## The tiers and what each needs
| Tier | Pipeline (ADR-0032) | What the PC needs | How the server knows |
|---|---|---|---|
| **CUDA** | Full: features, matching, SfM, depth maps, meshing | 1. An NVIDIA adapter (DXGI vendor ID `0x10DE`). 2. The NVIDIA driver loaded (`nvml.dll` loads and `nvmlInit_v2` succeeds). 3. Driver CUDA version ≥ the CUDA version the engine pack was built with. 4. Compute capability within the pack's compiled list. 5. Enough VRAM (threshold to be set from the test scans). 6. The pack's own probe succeeds | DXGI, then NVML, then the probe below |
| **Other GPU** | Same as CPU only, until an OpenCL, SYCL or CPU depth-map path passes the audit and the quality check | An AMD (`0x1002`) or Intel (`0x8086`) adapter | DXGI only; recorded for the tray and app, and for a later engine |
| **CPU only** | SfM on the CPU, then draft meshing from the sparse points | Nothing beyond the engine pack | Fallback when neither of the above applies |

### Why these thresholds
- **The engine never runs depth maps without CUDA.** AliceVision 3.3.0's `depthMapEstimation` calls `gpu::gpuSupportCUDA(2, 0)` and exits with "This program needs a CUDA-Enabled GPU (with at least compute capability 2.0)" otherwise. The check uses `cudaGetDeviceCount` and `cudaGetDeviceProperties`, and its VRAM argument defaults to 0 [G1].
- **The effective compute capability floor is the compiled list, not the 2.0 check.**
  - AliceVision 3.3.0 built with CUDA 12 compiles for compute capabilities 5.0, 5.2, 6.0, 6.1, 6.2, 7.0, 7.2, 7.5, 8.0, 8.6, 8.7, 8.9 and 9.0, plus PTX for 9.0 so newer GPUs can JIT-compile it [G2]. The 2025.1.0 release note says the same: "built with CUDA-12 and ... compatible with compute capability >= 5.0" [G3].
  - AliceVision's develop branch, which its Windows CI builds with CUDA 13.5.0, defaults to 7.5, 8.0, 9.0, 10.0 and 12.0 for CUDA 13 [G4]. A pack built from it would drop Maxwell, Pascal and Volta (5.x–7.0).
  - So the tier check must compare the GPU's compute capability with **the list the pack was built for**. The pack's manifest should record both its CUDA version and that list.
- **Feature extraction on the GPU** (PopSift) needs compute capability 5.2 per the Meshroom wiki [G5], but AliceVision runs CPU SIFT by default (`forceCpuExtraction` is true) [G1]. It does not change the tier.
- **VRAM:** neither AliceVision nor the wiki gives a minimum. The wiki's oldest recommended cards have 1–4 GB [G5]. Set the threshold from the P1 test scans; until then, record VRAM and do not gate on it.
- **Driver version:** a CUDA program needs a driver that supports its CUDA version. NVML reports the highest CUDA version the installed driver supports (`nvmlSystemGetCudaDriverVersion_v2`, for example 12090 for 12.9) [G6]. The simple, safe rule is "driver CUDA version ≥ the pack's build CUDA version". NVIDIA also documents "minor version compatibility" within one CUDA major version, which would relax this. That page is on docs.nvidia.com and was not reachable, so it is **unverified**: rely on the probe below instead of the relaxation.

## Step 1: list the adapters with DXGI
- **Crate:** `windows` (Microsoft), **MIT OR Apache-2.0** [G7]. Version 0.62.2 is already in `Cargo.lock` (the bridge pins `=0.62.2`) [G8]. The server uses `windows-sys` 0.61.2 today [G8]. `windows-sys` has no COM interface wrappers, so DXGI's COM calls are much simpler through `windows`. Features: `Win32_Graphics_Dxgi` (which pulls in `Win32_Graphics`) and `Win32_Foundation` for `LUID` [G7].
- **Calls** (all in `dxgi.dll`, present on every supported Windows) [G7]:
  1. `CreateDXGIFactory1::<IDXGIFactory1>()`.
  2. `IDXGIFactory1::EnumAdapters1(i)` for `i = 0, 1, …` until it returns `DXGI_ERROR_NOT_FOUND`.
  3. `IDXGIAdapter1::GetDesc1()`, which returns `DXGI_ADAPTER_DESC1`: `Description` (UTF-16 name), `VendorId`, `DeviceId`, `SubSysId`, `Revision`, `DedicatedVideoMemory`, `DedicatedSystemMemory`, `SharedSystemMemory`, `AdapterLuid` and `Flags`.
- **Skip the software adapter:** `Flags & DXGI_ADAPTER_FLAG_SOFTWARE` (value 2) marks Microsoft's software renderer [G7]. Its vendor ID is Microsoft's, `0x1414` [G9].
- **Vendor IDs** (PCI ID repository) [G9]: `0x10DE` NVIDIA, `0x1002` AMD, `0x8086` Intel, `0x1414` Microsoft.
- **What DXGI does not give:** the CUDA version, the compute capability, or whether the driver is healthy. Integrated GPUs report little dedicated memory, since they share system RAM. Use DXGI only to list adapters and to show names and vendors in the tray and the app.
- **Unverified:** whether DXGI enumeration behaves the same when the server runs as a Windows service (session 0) rather than in the user's session. Test it in P1.

## Step 2: NVIDIA details with NVML
NVML is the NVIDIA Management Library, part of the driver (the library behind `nvidia-smi`). It needs no CUDA Toolkit, and Refab ships nothing of NVIDIA's for it.

- **Crate:** `nvml-wrapper` 0.13.0, **MIT OR Apache-2.0** [G6]. Its dependencies are permissive:
  - `nvml-wrapper-sys` 0.10.0 (MIT OR Apache-2.0)
  - `libloading` 0.8 (ISC)
  - `bitflags`, `thiserror` 1.x and `static_assertions` (MIT OR Apache-2.0)
  - `wrapcenum-derive` 0.4.1, whose licence field uses the old form "MIT/Apache-2.0"; check that cargo-deny reads it as an OR when the crate is added [G6]
  - optional `serde`
  
  All are in the allow-list (`docs/licensing.md`).
- **It loads `nvml.dll` at run time** with `libloading`; nothing is linked at build time. "By default, initialization looks for ... "nvml.dll" on Windows. These default names should work for default installs" [G6]. `Nvml::builder().lib_path(...)` can point elsewhere [G6]. With no NVIDIA driver, `Nvml::init()` returns an error (`DriverNotLoaded`, or a library-loading error), which the server reads as "no CUDA tier" [G6].
- **Calls** [G6]:
  - `Nvml::init()`
  - `nvml.sys_driver_version()`: the driver version string, for the tray and logs.
  - `nvml.sys_cuda_driver_version()` (`nvmlSystemGetCudaDriverVersion_v2`), turned into major and minor with `cuda_driver_version_major` (`v / 1000`) and `cuda_driver_version_minor` (`(v % 1000) / 10`).
  - `nvml.device_count()` and `nvml.device_by_index(i)`.
  - `device.name()`.
  - `device.cuda_compute_capability()` (`nvmlDeviceGetCudaComputeCapability`), which returns `{ major, minor }`.
  - `device.memory_info()` (`nvmlDeviceGetMemoryInfo_v2`): total, free and used VRAM.
- **Choosing a GPU when there are several:** the Meshroom wiki says AliceVision splits depth maps equally across all CUDA GPUs, "so if you have 2 very different configurations it could also decrease the overall performance" [G5]. The server should pick the best NVIDIA device and limit the engine to it. CUDA's standard `CUDA_VISIBLE_DEVICES` variable accepts a GPU UUID (NVML `device.uuid()`); its documentation was not reachable, so this is **unverified**.
- **Alternatives considered:**

  | Option | Licence | Why not first choice |
  |---|---|---|
  | Run `nvidia-smi --query-gpu=name,compute_cap,memory.total,driver_version --format=csv` | NVIDIA tool, shipped with the driver; we only call it | It parses text, and `compute_cap` exists only in newer drivers (unverified: docs blocked). Fine as a diagnostic |
  | `cudarc` 0.19.10 (CUDA driver API, `cuDeviceGetAttribute`) | MIT OR Apache-2.0 [G10] | Loads `nvcuda.dll`, which is also in the driver; it gives the same data as NVML. It adds a second large binding without need |
  | `wgpu` 30.0.2 adapter info | MIT OR Apache-2.0 [G10] | A whole graphics stack to read a name and vendor; no CUDA data |
  | `opencl3` 0.12.4 / `cl3` 0.13.2 | Apache-2.0 [G10] | Only useful once an OpenCL engine exists (none passes the audit today) |

## Step 3: confirm with the engine's own probe
The engine pack contains `aliceVision_hardwareResources` (in 3.3.0, in the 2023.3.0 bundle and in the current nightly) [G1][G11]. It prints, for each CUDA device, the name, compute capability, total and available memory, and the system RAM. It uses the same CUDA runtime calls as `depthMapEstimation` [G1].

The server should run it once per engine-pack install, driver change or tier change, as a separate process like the other AliceVision programs (ADR-0032). The CUDA tier is recorded only if it reports a CUDA device. This catches what NVML cannot:
- a driver too old for the pack's CUDA runtime (`cudaGetDeviceCount` fails);
- a GPU whose architecture is not in the pack's compiled list.

It also checks whatever the minor-version compatibility question above turns out to be, on the real machine.

## Choosing and changing the tier
1. **No engine pack installed:** scans are off (ADR-0032). Record the detected hardware anyway, so the tray can say which tier the pack would use.
2. **CUDA tier:** DXGI finds an NVIDIA adapter, **and** NVML initialises, **and** some device passes all of these:
   - the driver CUDA version is at least the pack's;
   - the compute capability is in the pack's list (or newer than its last entry, covered by the pack's PTX);
   - the VRAM is at least the threshold, once one is set;
   
   **and** the `hardwareResources` probe confirms that device.
3. **Other GPU:** an AMD or Intel adapter, and no CUDA tier. Today this runs **the CPU-only pipeline**, as ADR-0032 says. MeshroomCL fails the licence audit. AliceVision's SYCL depth-map backend (develop, unreleased) builds with AdaptiveCpp, which on Windows supports "CPU and CUDA backends" only [G12][G13]. So no AMD/Intel GPU path exists for Windows yet; record the tier so a later engine can use it.
4. **CPU only:** everything else, including a CUDA machine whose probe fails. The Assistant says the result is a draft (ADR-0032).
5. **Pinning:** the person can pin a lower tier in the tray (ADR-0032). The server stores the pin and never picks above it.
6. **Retry:** if a CUDA run fails, the job retries once on the CPU tier and says so (ADR-0032). Keep the failing node and its exit status, so the tray can suggest a driver update.
7. **When to detect again:** at server start, when the engine pack changes, and when NVML's driver version changes. Detection is cheap. Run the probe only when the inputs change.

## Recommendation
- Detect in the server with two crates, both **MIT OR Apache-2.0** and inside the allow-list:
  - **`windows`** 0.62.2 (already locked), with `Win32_Graphics_Dxgi`, to list adapters;
  - **`nvml-wrapper`** 0.13.0 (new; pin it when added), to read the driver's CUDA version, each NVIDIA GPU's compute capability and its VRAM.
- Confirm the CUDA tier by running the pack's `aliceVision_hardwareResources` once per change.
- Record in the engine pack's manifest the CUDA version it was built with and its compiled compute-capability list. Compare against those, not fixed numbers.
- Treat AMD and Intel as **Other GPU, running the CPU pipeline**, until an engine path passes the licence audit and the quality check on the test scans.
- Set the VRAM threshold, and any CPU-tier time limits, from the P1 test scans.
- Do not use `nvidia-smi` for detection (text parsing). Do not add `cudarc`, `wgpu` or `opencl3` for detection.
- This is a spec matter for P1-01 (it owns `docs/specs/`). Nothing here changes a spec.

## Open questions for the lawyer (M4)
1. Loading NVIDIA's `nvml.dll` and running `nvidia-smi` (both installed with the user's driver, not shipped by us): any term in the driver's licence that limits a third-party application calling them? (Not read: the driver licence is on nvidia.com.)
2. Does the CUDA EULA's 1.2.6 clause (no use where failure could cause injury) reach GPU *detection*, or only the CUDA libraries in the engine pack? (See the licence audit, question 1.)
3. If the engine pack links the CUDA runtime statically (`cudart_static.lib` is in Attachment A [G14]), are the notice duties the same as for shipping `cudart64_*.dll`?

## Sources
All read on 2026-12-03.
- [G1] AliceVision v3.3.0 sources: `src/aliceVision/gpu/gpu.cpp` and `gpu.hpp` (`gpuSupportCUDA`, `gpuInformationCUDA`), `src/software/pipeline/main_depthMapEstimation.cpp` (lines 250–254), `src/software/utils/main_hardwareResources.cpp`, `meshroom/aliceVision/FeatureExtraction.py` (`forceCpuExtraction`). https://github.com/alicevision/AliceVision/tree/v3.3.0
- [G2] AliceVision v3.3.0 `src/CMakeLists.txt`, lines 692–734 (CUDA ≥ 11.0; compute capability list per CUDA version; PTX for the last entry). https://github.com/alicevision/AliceVision/blob/v3.3.0/src/CMakeLists.txt
- [G3] Meshroom 2025.1.0 release page. https://github.com/alicevision/Meshroom/releases/tag/v2025.1.0
- [G4] AliceVision develop (d6f887e, 2026-12-02): `src/cmake/deps/cuda.cmake` (default compute capabilities per CUDA version), `src/CMakeLists.txt` (`CMAKE_CUDA_ARCHITECTURES` "all-major"), `.github/workflows/build-windows.yml` (`CUDA_VERSION: '13.5.0'`). https://github.com/alicevision/AliceVision/tree/develop
- [G5] Meshroom wiki (630f5e2, 2025-10-25): https://github.com/alicevision/meshroom/wiki/GPU-recommendation, https://github.com/alicevision/meshroom/wiki/Multiple-GPUs, https://github.com/alicevision/meshroom/wiki/GPU-usage.
- [G6] `nvml-wrapper` 0.13.0 crate source and `Cargo.toml`, https://crates.io/crates/nvml-wrapper (downloaded from https://static.crates.io/crates/nvml-wrapper/nvml-wrapper-0.13.0.crate): `src/lib.rs` (`LIB_PATH = "nvml.dll"`, `init`, `builder`, `sys_cuda_driver_version`, `cuda_driver_version_major/minor`), `src/device.rs` (`cuda_compute_capability`, `memory_info`). Also `nvml-wrapper-sys` 0.10.0, https://crates.io/crates/nvml-wrapper-sys.
- [G7] `windows` 0.62.2 crate source (`Cargo.toml` licence and features; `src/Windows/Win32/Graphics/Dxgi/mod.rs`: `CreateDXGIFactory1`, `DXGI_ADAPTER_DESC1`, `DXGI_ADAPTER_FLAG_SOFTWARE`), https://crates.io/crates/windows/0.62.2.
- [G8] This repository at 4b3d3d9: `Cargo.lock` (`windows` 0.62.2), `apps/bridge/crates/core/Cargo.toml` (`windows = "=0.62.2"`), `services/api/Cargo.toml` (`windows-sys` 0.61.2).
- [G9] PCI ID repository, `pci.ids` (fbdfbfa, 2026-12-02): vendors `10de`, `1002`, `8086`, `1414`. https://github.com/pciutils/pciids
- [G10] crates.io API, https://crates.io/api/v1/crates/<name>, for `cudarc` (0.19.10), `wgpu` (30.0.2), `opencl3` (0.12.4), `cl3` (0.13.2), `libloading` (0.9.1): latest version and licence.
- [G11] Meshroom nightly central directory (contains `aliceVision/bin/aliceVision_hardwareResources.exe`), https://github.com/alicevision/Meshroom/releases/download/nightly/Meshroom-2026.12.02-2587c56-windows-full.zip, read by range request.
- [G12] AliceVision develop, `src/aliceVision/depthMap_sycl` and the SYCL options in `src/CMakeLists.txt`. https://github.com/alicevision/AliceVision/tree/develop/src/aliceVision/depthMap_sycl
- [G13] AdaptiveCpp (5bb4b6b), `doc/installing.md` and `LICENSE` (BSD-2-Clause). https://github.com/AdaptiveCpp/AdaptiveCpp
- [G14] CUDA EULA, Attachment A, as shipped in `nvidia_cuda_runtime_cu12-12.9.79` (`.dist-info/licenses/License.txt`: "cudart.dll, cudart_static.lib, cudadevrt.lib"). https://pypi.org/project/nvidia-cuda-runtime-cu12/12.9.79/
