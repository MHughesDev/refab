# P1-03 · Worker protocol and design document types

**Milestone:** P1 · **Status:** planned · **Depends on:** [P1-01](p1-01-photos-cad-specs.md)

## Goal
Add the worker protocol messages and the design document (schema version 1) to `packages/protocol` from `worker-protocol.md` and `design-document.md`, exported to JSON Schema and TypeScript as today, and to Python (pydantic models in `services/workers`, checked equal to the JSON Schema by a test).

## Owns (may create and change)
- packages/protocol/src/worker/**
- packages/protocol/src/design/**
- packages/protocol/src/lib.rs (exports only)
- packages/protocol/schema/** and packages/protocol/ts/** (generated)
- services/workers/src/refab_workers/protocol/**
- services/workers/tests/test_protocol*.py

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/mobile/** and apps/bridge/** unless listed (M1-21 and the tray are in flight)
- Safety settings, approval or permission code paths (CLAUDE.md rules 1-6)
- packages/protocol/src/** other than the paths listed
- services/api/**

## Implements
- [worker-protocol](../specs/worker-protocol.md)
- [design-document](../specs/design-document.md)
- [roadmap › P1 — Photos → CAD (in parallel with M1; ADR-0031, ADR-0032)](../roadmap.md)

## Decisions it follows
- [ADR-0014](../decisions/0014-languages-rust-core-python-workers-typescript-ui.md)
- [ADR-0031](../decisions/0031-photos-to-cad-is-core-on-the-pc.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `just schema` produces no diff after the change
- [ ] round-trip tests for every message in Rust and Python
- [ ] the spec's design document examples parse, and documents outside the schema are refused with a named error
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- worker-protocol.md and design-document.md if the work shows a gap
- (no architecture parts)
