# P1-08 · CAD worker: the design document on build123d

**Milestone:** P1 · **Status:** planned · **Depends on:** [P1-02](p1-02-photos-cad-licence-audit-and-gpu.md), [P1-03](p1-03-worker-protocol-and-design-document-types.md), [P1-05](p1-05-python-worker-runtime-packaging-and-licence.md), [P1-15](p1-15-build-the-engine-pack-and-the.md)

## Goal
The worker that builds a part from a design document with build123d on Open CASCADE, refuses anything outside the schema, splits a part larger than the target printer's build volume into pieces that fit with joints (ADR-0033), and exports STEP, STL, 3MF, a GLB for the 3D preview, PNG renders and the key dimensions.

## Owns (may create and change)
- services/workers/src/refab_workers/cad/**
- services/workers/src/refab_workers/render/**
- services/workers/tests/cad/**
- services/workers/pyproject.toml (dependencies only)
- uv.lock

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/mobile/** and apps/bridge/** unless listed (M1-21 and the tray are in flight)
- Safety settings, approval or permission code paths (CLAUDE.md rules 1-6)
- services/api/**
- other worker modules

## Implements
- [design-document](../specs/design-document.md)
- [worker-protocol](../specs/worker-protocol.md)
- [roadmap › P1 — Photos → CAD (in parallel with M1; ADR-0031, ADR-0032)](../roadmap.md)

## Decisions it follows
- [ADR-0031](../decisions/0031-photos-to-cad-is-core-on-the-pc.md)
- [ADR-0032](../decisions/0032-photos-to-cad-engines-and-licences.md)
- [ADR-0034](../decisions/0034-engine-pack-and-native-library-licences.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] the spec's examples build, with volumes and bounding boxes as expected
- [ ] `split_parts_each_fit_the_build_volume` with joints and clearance
- [ ] every feature kind has a test
- [ ] documents outside the schema, or over the limits, are refused before the kernel runs
- [ ] nothing in the worker evaluates text as code (a test greps for eval, exec, compile and imports from the document)
- [ ] `just check` and `just licenses`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- design-document.md if needed
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`cad-agent`, `renders`
