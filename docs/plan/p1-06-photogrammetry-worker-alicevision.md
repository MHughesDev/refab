# P1-06 · Photogrammetry worker (AliceVision)

**Milestone:** P1 · **Status:** planned · **Depends on:** [P1-02](p1-02-photos-cad-licence-audit-and-gpu.md), [P1-05](p1-05-python-worker-runtime-packaging-and-licence.md), [P1-15](p1-15-build-the-engine-pack-and-the.md)

## Goal
The worker that turns photos into a mesh with AliceVision's command-line pipeline for the compute tier, locates the engine pack, reports progress per stage, and falls back to the CPU tier once on a GPU failure. Tested with a fake AliceVision that writes known outputs; one optional slow test on a real engine pack.

## Owns (may create and change)
- services/workers/src/refab_workers/photogrammetry/**
- services/workers/tests/photogrammetry/**
- services/workers/tests/fixtures/photogrammetry/** (small)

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
- [ ] the pipeline per tier matches the spec (checked against the fake engine's recorded calls)
- [ ] missing engine pack: a clear error the Assistant can relay
- [ ] GPU failure retries once on the CPU tier
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- photos-to-cad.md if needed
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`photo-mesh`
