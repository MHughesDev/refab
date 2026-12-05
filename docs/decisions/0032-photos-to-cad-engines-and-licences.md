# Photos → CAD engines: AliceVision, build123d on Open CASCADE, permissive mesh tools

## Status
Accepted (2026-12-03). Owner's choice of engines. Amends ADR-0013 and ADR-0028 with one licence exception (Open CASCADE, below). Follows ADR-0031. Amended by ADR-0034 (our own engine pack and OCP build; no allowed GPU engine for AMD and Intel yet).

## Context and Problem Statement
ADR-0031 puts Photos → CAD in v1, on the PC. Everything Refab ships is distributed (ADR-0028), so every engine we ship has to fit `docs/licensing.md`, and it has to run on whatever graphics the PC has. Which engines, how do they reach the PC, and which licence terms do we accept?

## Decision Drivers
- Quality of reconstruction and of the CAD kernel (real B-rep solids, STEP export, fillets).
- Licences: nothing GPL or AGPL ships; file-level MPL-2.0 is allowed.
- Different GPUs: NVIDIA, AMD, Intel and none.
- Install size and a predictable Windows build.

## Considered Options
**Photogrammetry**
1. **AliceVision (Meshroom's engine), MPL-2.0, run as its command-line programs** (chosen by the owner).
2. COLMAP, BSD (built without its optional GPL parts): good, but its dense reconstruction also needs CUDA, and its meshing needs CGAL (GPL) or an external mesher.
3. OpenMVS: AGPL, never shipped (`docs/licensing.md`, item 3).

**CAD kernel**
1. **build123d (Apache-2.0) on OCP (Apache-2.0) and Open CASCADE (OCCT, LGPL-2.1 with the Open CASCADE exception)** (chosen by the owner).
2. A permissive-only kernel (e.g. manifold3d, Apache-2.0): meshes only, no B-rep, no STEP, no true fillets.
3. CadQuery: the same OCCT underneath; build123d's API suits a feature tree better.

## Decision Outcome
**Photogrammetry: AliceVision.** The photogrammetry worker drives AliceVision's command-line programs as separate processes, with a fixed pipeline per compute tier (ADR-0031):
- **CUDA:** the full pipeline (feature extraction, matching, structure from motion, depth maps, meshing, texturing off).
- **Other GPU:** the full pipeline only if an OpenCL or CPU depth-map path passes the licence audit and a quality check on the test scans (e.g. MeshroomCL); until then, the CPU tier.
- **CPU only:** structure from motion on the CPU, then meshing from the sparse points ("draft meshing"). Coarse; the Assistant says so and suggests more photos or the measurements path.

The tier is chosen from GPU detection: the server lists the graphics adapters (DXGI) and, for NVIDIA, the driver's CUDA version and the GPU's compute capability; the server picks the highest tier the installed engine supports. A person can pin a lower tier in the tray (a bad driver, a busy GPU). If a GPU run fails, the job retries once on the CPU tier and says so.

**The engine pack.** AliceVision is large, so it is an **optional component**: the installer offers it, and the tray can add it later. Refab ships an engine pack whose contents passed the audit below: either AliceVision's official Windows release, or our own CI build of it from source with only allowed dependencies. It sits in its own folder with its licences and notices and is replaceable. Without it, scans are off and the measurements and upload paths still work.

**The audit (before the engine pack ships).** Every library inside the pack is listed with its licence. Nothing GPL, LGPL (other than the exception below) or AGPL may be in it; a dependency that is (for example a GPL-built linear-algebra library) means building our own pack without it. NVIDIA's CUDA runtime libraries ship only as far as NVIDIA's licence lets them be redistributed. The audit is a work package in P1; its result goes into `docs/licensing.md`.

**CAD: build123d on Open CASCADE, with one licence exception.** The CAD worker interprets the design document (ADR-0031) with build123d. OCCT is LGPL-2.1 with the Open CASCADE exception. It may ship **only** under these conditions:
- unmodified, as its own dynamic libraries (DLLs) in their own folder, loaded only by the Python CAD worker, a separate process from the server and the bridge; nothing statically links it;
- the user can replace those libraries with another build of the same version;
- its licence text, the exception, and where to get the exact source ship with the install (third-party notices);
- if we ever change OCCT, we publish the changes.

This is the only LGPL component allowed to ship. Any other needs its own ADR. GPL and AGPL stay never.

**Mesh work: permissive tools only.** trimesh (MIT), manifold3d (Apache-2.0) and NumPy/SciPy (BSD) for cleanup, repair, booleans, scale and measurement; Open3D (MIT) if needed. PyMeshLab and pymeshfix (GPL) are not used and leave `workers-copyleft.txt`.

**Python.** The workers run on the Windows embeddable CPython (PSF-2.0, ADR-0026), pinned, with pinned wheels, in their own folder under the install. CI's licence check reads that environment; `workers-copyleft.txt` is replaced by an LGPL list holding only OCCT's packages.

**Running the workers.** Each worker run is a process the server starts in a Windows job object with memory and time limits, a working folder per job, and an outbound block in Windows Firewall for the worker and engine programs (added by the installer, which already adds the server's inbound rule). The worker protocol is defined in `packages/protocol`.

**Previews.** The CAD worker exports STL, 3MF and STEP, plus a GLB the app shows as a 3D preview (three.js, MIT) and PNG renders for the chat.

## Consequences
- Good: a full B-rep CAD kernel (STEP export, fillets), and strong reconstruction on NVIDIA GPUs.
- Good: every other component stays permissive or file-level MPL.
- Bad: one LGPL component ships. The conditions above keep it replaceable and separate; the legal review before launch (roadmap M4) covers it.
- Bad: on AMD, Intel or no GPU, scans are coarser until an OpenCL path passes the audit.
- Bad: the engine pack is large and may need our own build. It is optional, so the rest of Refab installs without it.
