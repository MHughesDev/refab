# The engine pack's OpenCV includes contrib (for `optflow`), from the vcpkg registry

## Status
Accepted (2026-12-03), by the orchestrator under the owner's standing approval. Amends ADR-0052 (which OpenCV the engine pack builds) and ADR-0034's "no contrib" for OpenCV; everything else in both stands.

## Context and Problem Statement
With `ALICEVISION_USE_OPENCV` on (ADR-0052), AliceVision v3.3.7's configure asks for OpenCV with the components `core imgproc video imgcodecs videoio features2d optflow photo` (`src/CMakeLists.txt`). `optflow` is an `opencv_contrib` module, and the engine pack built OpenCV without contrib, so the next run stopped at `Could NOT find OpenCV (missing: optflow)` and again at `Can't use CCTAG without OPENCV`.

The OpenCV port came from AliceVision's own overlay (`vcpkg/overlay_ports/opencv4`, 4.11.0 port-version 4: upstream's port plus a CUDA-only patch). In that port the `contrib` feature also depends on HDF5 and Tesseract, which Photos → CAD does not use and the licence audit leaves out (`docs/research/photos-to-cad-licences.md`).

## Decision Drivers
- CCTag (scale from the printed card) is core to Photos → CAD (ADR-0031, ADR-0052).
- Licences (ADR-0030, ADR-0034): no GPL, LGPL (other than Open CASCADE) or AGPL; no FFmpeg, IPP or `nonfree` code.
- Ship and build only what the pipeline needs.

## Considered Options
1. **Upstream's port at 4.11.0 port-version 9, with `contrib`.** In that version HDF5 (`hdf`), Tesseract (`text`), `sfm`, `ovis` and `freetype` are features of their own, so `contrib` needs only `calib3d`.
2. **AliceVision's overlay with `contrib`:** builds and ships HDF5 and Tesseract (and Tesseract's dependencies) for nothing.
3. **Patch AliceVision's CMake** to drop `optflow`: modifies AliceVision, which ADR-0034 and ADR-0052 avoid.

## Decision Outcome
Option 1. `tools/engine-pack/vcpkg.json` asks for `opencv4` with only the `contrib` feature and overrides it to 4.11.0 port-version 9; `prepare_overlays.py` no longer copies AliceVision's `opencv4` overlay (its only change from upstream is a CUDA patch, and OpenCV's CUDA is off). `ALICEVISION_USE_OPENCV_CONTRIB` stays off, so AliceVision's own contrib algorithms (camera calibration with `mcc`) are not built.

### Consequences
- **Good:** AliceVision configures with OpenCV and CCTag; nothing GPL, LGPL, AGPL, `nonfree`, FFmpeg or IPP is added. `opencv_contrib` is Apache-2.0, like OpenCV.
- **Good:** the assembly copies only the DLLs the pack's programs load (`assemble.py`), so contrib modules AliceVision does not link (and the data some of them download at build time) are built but not shipped; the licence list checks every DLL that does ship.
- **Bad:** the OpenCV build takes longer, and the pack carries the few contrib DLLs `optflow` needs (`opencv_optflow`, `opencv_ximgproc`).
