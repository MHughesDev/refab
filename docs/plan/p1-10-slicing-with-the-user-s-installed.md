# P1-10 · Slicing with the user's installed slicer

**Milestone:** P1 · **Status:** planned · **Depends on:** [P1-01](p1-01-photos-cad-specs.md), [M1-22](m1-22-printer-profile-detect-report-and-store.md)

## Goal
Find an installed OrcaSlicer or PrusaSlicer, slice an STL/3MF through its command line with the printer's effective profile (ADR-0033: build volume, nozzle, levelling, limits), and feed the G-code into the existing print job path (`draft → slicing → ready`), so uploaded models and approved designs print. Refab never bundles or downloads a slicer.

## Owns (may create and change)
- services/api/src/slicing/** (new)
- services/api/src/jobs/** (only the slicing hand-off the spec names)
- services/api/src/tools/** (`slice` only)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/mobile/** and apps/bridge/** unless listed (M1-21 and the tray are in flight)
- Safety settings, approval or permission code paths (CLAUDE.md rules 1-6)
- services/workers/**

## Implements
- [job-lifecycle](../specs/job-lifecycle.md)
- [mcp-tools](../specs/mcp-tools.md)
- [licensing](../licensing.md)
- [roadmap › P1 — Photos → CAD (in parallel with M1; ADR-0031, ADR-0032)](../roadmap.md)

## Decisions it follows
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)
- [ADR-0031](../decisions/0031-photos-to-cad-is-core-on-the-pc.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] a fake slicer binary proves the command line, timeouts and errors
- [ ] no slicer installed: a clear message, and ready G-code still works
- [ ] sliced G-code goes through the G-code scan and approval like any other
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- jobs-api.md, mcp-tools.md if needed
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`slicer`
