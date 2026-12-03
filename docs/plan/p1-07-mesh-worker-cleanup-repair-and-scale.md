# P1-07 · Mesh worker: cleanup, repair and scale

**Milestone:** P1 · **Status:** planned · **Depends on:** [P1-02](p1-02-photos-cad-licence-audit-and-gpu.md), [P1-05](p1-05-python-worker-runtime-packaging-and-licence.md)

## Goal
The worker that removes the ground, repairs and scales the reconstructed mesh from the scale card, and measures meshes (`measure_model`), with permissive libraries only.

## Owns (may create and change)
- services/workers/src/refab_workers/mesh/**
- services/workers/tests/mesh/**
- services/workers/tests/fixtures/mesh/** (small)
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
- [photos-to-cad](../specs/photos-to-cad.md)
- [worker-protocol](../specs/worker-protocol.md)
- [roadmap › P1 — Photos → CAD (in parallel with M1; ADR-0031, ADR-0032)](../roadmap.md)

## Decisions it follows
- [ADR-0032](../decisions/0032-photos-to-cad-engines-and-licences.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] a synthetic scan of a known box with the scale card comes out within the spec's tolerance
- [ ] ground removal and watertight repair on fixtures
- [ ] measurements match known dimensions
- [ ] `just check` and `just licenses`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- photos-to-cad.md if needed
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`mesh-clean`
