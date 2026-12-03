# P1-12 · Photos → CAD end to end

**Milestone:** P1 · **Status:** planned · **Depends on:** [P1-06](p1-06-photogrammetry-worker-alicevision.md), [P1-07](p1-07-mesh-worker-cleanup-repair-and-scale.md), [P1-08](p1-08-cad-worker-the-design-document-on.md), [P1-09](p1-09-designs-in-the-server-state-machine.md), [P1-10](p1-10-slicing-with-the-user-s-installed.md), [P1-11](p1-11-app-capture-and-3d-preview-cards.md)

## Goal
End-to-end tests of P1's exit criteria against the real server and workers with the fake engines, and a hardware checklist for the owner: a description-and-measurements bracket and a scanned object, on their PC's tier, printed on the Ender 3.

## Owns (may create and change)
- tests/e2e/** (P1 files only)
- docs/plan/hardware-checklist-photos-to-cad.md (new)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/mobile/** and apps/bridge/** unless listed (M1-21 and the tray are in flight)
- Safety settings, approval or permission code paths (CLAUDE.md rules 1-6)
- product code (report gaps to the orchestrator)

## Implements
- [roadmap › P1 — Photos → CAD (in parallel with M1; ADR-0031, ADR-0032)](../roadmap.md)
- [photos-to-cad](../specs/photos-to-cad.md)

## Decisions it follows
- [ADR-0031](../decisions/0031-photos-to-cad-is-core-on-the-pc.md)
- [ADR-0032](../decisions/0032-photos-to-cad-engines-and-licences.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] each P1 exit criterion in the roadmap has a passing test or a hardware checklist step
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- roadmap.md P1 status line
- (no architecture parts)
