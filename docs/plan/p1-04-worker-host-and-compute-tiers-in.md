# P1-04 · Worker host and compute tiers in the server

**Milestone:** P1 · **Status:** planned · **Depends on:** [P1-01](p1-01-photos-cad-specs.md), [P1-03](p1-03-worker-protocol-and-design-document-types.md)

## Goal
In the server: detect the PC's graphics and record the compute tier; start each worker run as a separate process with time and memory limits (a Windows job object; a portable fallback for Linux CI), a folder per job and no network; speak the worker protocol; cancel, retry and report. Expose the tier to the app and the tray.

## Owns (may create and change)
- services/api/src/workers/** (new)
- services/api/src/app.rs and main.rs (wiring only)
- services/api/Cargo.toml (new dependencies, allowed licences)
- services/api/migrations/** (only new files for worker runs and the tier)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/mobile/** and apps/bridge/** unless listed (M1-21 and the tray are in flight)
- Safety settings, approval or permission code paths (CLAUDE.md rules 1-6)
- services/api/src/{jobs,fleet,policy,tools,assistant}/**
- services/workers/**

## Implements
- [worker-protocol](../specs/worker-protocol.md)
- [photos-to-cad](../specs/photos-to-cad.md)
- [roadmap › P1 — Photos → CAD (in parallel with M1; ADR-0031, ADR-0032)](../roadmap.md)

## Decisions it follows
- [ADR-0018](../decisions/0018-crate-layout-and-module-boundaries.md)
- [ADR-0031](../decisions/0031-photos-to-cad-is-core-on-the-pc.md)
- [ADR-0032](../decisions/0032-photos-to-cad-engines-and-licences.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] a fake worker (a test binary) proves start, progress, result, error, cancel and the time limit
- [ ] a run over its memory limit is stopped and reported
- [ ] the tier is detected from injected adapter lists (CUDA, AMD, Intel, none) and a pinned lower tier wins
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- worker-protocol.md, photos-to-cad.md if needed
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`worker-runner`
