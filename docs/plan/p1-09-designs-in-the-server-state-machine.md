# P1-09 · Designs in the server: state machine, API and tools

**Milestone:** P1 · **Status:** planned · **Depends on:** [P1-01](p1-01-photos-cad-specs.md), [P1-03](p1-03-worker-protocol-and-design-document-types.md), [P1-04](p1-04-worker-host-and-compute-tiers-in.md), [P1-13](p1-13-projects-in-the-server.md)

## Goal
The design module of the server: the design state machine in SQLite, design versions and files, the worker runs it starts, the design tools of `mcp-tools.md` in the shared tool layer, and the hand-off of an approved design version to slicing.

## Owns (may create and change)
- services/api/src/designs/** (new)
- services/api/src/tools/** (the design tools only: new files and the registry lines)
- services/api/src/http/** (design routes only)
- services/api/migrations/** (new files only)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/mobile/** and apps/bridge/** unless listed (M1-21 and the tray are in flight)
- Safety settings, approval or permission code paths (CLAUDE.md rules 1-6)
- services/api/src/{jobs,fleet,policy}/**
- services/workers/**

## Implements
- [job-lifecycle › Design states](../specs/job-lifecycle.md)
- [mcp-tools › Design tools (P1, ADR-0031)](../specs/mcp-tools.md)
- `photos-to-cad.md` (new, written by P1-01)
- [roadmap › P1 — Photos → CAD (in parallel with M1; ADR-0031, ADR-0032)](../roadmap.md)

## Decisions it follows
- [ADR-0007](../decisions/0007-job-lifecycle-state-machine-in-postgres.md)
- [ADR-0012](../decisions/0012-mcp-as-thin-layer.md)
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0031](../decisions/0031-photos-to-cad-is-core-on-the-pc.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] every design transition, with its actor, against a fake worker host
- [ ] the design tools follow the tool layer's check order and scopes
- [ ] an agent cannot approve a design version for printing
- [ ] a design document outside the schema is refused by the tool with a named error
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- job-lifecycle.md and mcp-tools.md if needed
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`jobs-design`
