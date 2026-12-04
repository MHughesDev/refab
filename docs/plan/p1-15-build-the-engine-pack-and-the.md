# P1-15 · Build the engine pack and the OCP wheel in CI

**Milestone:** P1 · **Status:** done · **Depends on:** [P1-02](p1-02-photos-cad-licence-audit-and-gpu.md)

## Goal
Windows CI jobs (cached) that build, per ADR-0034 and the P1 audit: (1) the photogrammetry engine pack from an AliceVision 3.3.x tag with vcpkg, Ceres without SuiteSparse, OpenCV, ONNX and USD off, OpenImageIO without FFmpeg, LibRaw and FreeType, holding only the command-line programs the pipelines run, the camera sensor database, the CUDA Attachment A DLLs it imports and the notices; (2) an OCP wheel with Open CASCADE built without FreeImage, its DLLs under their real names in their own folder, with licence files. Each build lists every DLL with its licence and fails on GPL, LGPL (other than Open CASCADE), AGPL or unknown.

## Owns (may create and change)
- .github/workflows/engine-pack.yml (new)
- tools/engine-pack/** (new: vcpkg manifest, overlay ports, build scripts, the licence list)
- tools/ocp-wheel/** (new)
- docs/research/photos-to-cad-licences.md (results of the real build)
- docs/licensing.md (the P1 rows)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/mobile/** and apps/bridge/** unless listed (M1-21 and the tray are in flight)
- Safety settings, approval or permission code paths (CLAUDE.md rules 1-6)
- services/**
- apps/**

## Implements
- [licensing](../licensing.md)
- [photos-to-cad-licences](../research/photos-to-cad-licences.md)
- [roadmap › P1 — Photos → CAD (in parallel with M1; ADR-0031, ADR-0032)](../roadmap.md)

## Decisions it follows
- [ADR-0032](../decisions/0032-photos-to-cad-engines-and-licences.md)
- [ADR-0034](../decisions/0034-engine-pack-and-native-library-licences.md)

## Done when (proof)
Proved by engine-pack run 47262370037 on a8162ac (all four jobs green; artifacts: the pack, the OCP wheel, the OCCT source) and CI on the same commit.
Every item is a test or command that must pass, run by the orchestrator on review.
- [x] the engine-pack job builds on windows-latest and uploads the pack as a CI artifact
- [x] the pack's DLL licence list has no GPL, AGPL, unknown, and no LGPL
- [x] `aliceVision_hardwareResources` runs from the pack in CI
- [x] the OCP job builds a wheel whose Open CASCADE DLLs keep their real names; `import OCP` loads no FreeImage or LibRaw
- [x] build123d imports and makes a box with that wheel on Windows
- [x] `just check` passes; no new warnings
- [x] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- docs/licensing.md
- docs/research/photos-to-cad-licences.md
- (no architecture parts)

## Notes
- Start from the audit's Recommendation section, item 2 and item 4.
- Cache vcpkg binaries between runs; the first build may take hours. Make the jobs manual or nightly, not on every push.
