# AliceVision in the engine pack is built with OpenCV, because CCTag needs it

## Status
Accepted (2026-12-03), by the orchestrator under the owner's standing approval. Amends ADR-0034 (one switch of the engine pack's AliceVision build); everything else in ADR-0034 stands.

## Context and Problem Statement
ADR-0034 builds the engine pack from AliceVision 3.3.x "with OpenCV, ONNX and USD off". The first full Windows run of `engine-pack.yml` on AliceVision v3.3.7 stopped at configure: `Can't use CCTAG without OPENCV` (`src/CMakeLists.txt`). CCTag is the marker detector that Photos → CAD uses for scale (the printed card's 30 mm markers; `photos-to-cad.md`), so it cannot be turned off. The engine pack's dependencies already include OpenCV 4.11 (`opencv4`, Apache-2.0) because CCTag itself needs it; only AliceVision's own `ALICEVISION_USE_OPENCV` switch was off.

## Decision Drivers
- Scale from the printed card is core to Photos → CAD (ADR-0031).
- Licences (ADR-0030, ADR-0034, `docs/licensing.md`): nothing GPL, LGPL (other than Open CASCADE) or AGPL; no FFmpeg; no Intel IPP; no `nonfree` code.
- The pack's size.

## Considered Options
1. **Turn `ALICEVISION_USE_OPENCV` on**, with `ALICEVISION_USE_OPENCV_CONTRIB` off, against the OpenCV we already build (vcpkg `opencv4` with default features off: no contrib, nonfree, CUDA, dnn, FFmpeg or IPP).
2. **Turn CCTag off** and find scale another way (AprilTag, which is off for its own reasons, or a different card).
3. **Patch AliceVision's CMake** to build CCTag without its OpenCV check.

## Decision Outcome
Option 1. The OpenCV in question is already in the pack and already Apache-2.0 with the risky features off; AliceVision linking to it adds no new licence. ADR-0034's intent for OpenCV (no FFmpeg, IPP or nonfree code, no CUDA modules adding hundreds of MB) is kept by the features, not by the AliceVision switch. Option 2 removes a core feature; option 3 modifies AliceVision, which ADR-0034 avoids.

### Consequences
- `tools/engine-pack/build-alicevision.ps1` sets `-DALICEVISION_USE_OPENCV=ON` and keeps `-DALICEVISION_USE_OPENCV_CONTRIB=OFF`.
- The pack's licence list (every DLL, from vcpkg's copyright files) still fails the build on GPL, LGPL (other than Open CASCADE), AGPL or unknown, so an OpenCV feature that pulled one in would stop the build.
- AliceVision programs that use OpenCV may now be in the pack; the pack still holds only the programs our pipelines run.
