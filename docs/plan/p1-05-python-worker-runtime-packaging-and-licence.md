# P1-05 · Python worker runtime, packaging and licence check

**Milestone:** P1 · **Status:** planned · **Depends on:** [P1-01](p1-01-photos-cad-specs.md), [P1-02](p1-02-photos-cad-licence-audit-and-gpu.md), [P1-03](p1-03-worker-protocol-and-design-document-types.md)

## Goal
Make `services/workers` a real worker: the protocol loop, job folder handling and a command per worker kind; package the Windows embeddable CPython with pinned wheels into the install; tighten the Python licence check so `workers-copyleft.txt` may name only Open CASCADE's packages and GPL is always refused; add the native-file licence check of ADR-0034 (every DLL and `.pyd` in the workers' environment mapped to a reviewed licence) and the licences ADR-0034 allows in native code.

## Owns (may create and change)
- services/workers/** (except the worker modules of P1-06, P1-07 and P1-08)
- .github/license-allowlists/check_licenses.py and workers-copyleft.txt
- justfile (worker recipes)
- .github/workflows/ci.yml (the workers job and the Windows packaging step)
- apps/bridge/src-tauri/tauri.conf.json (the bundled workers folder only)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/mobile/** and apps/bridge/** unless listed (M1-21 and the tray are in flight)
- Safety settings, approval or permission code paths (CLAUDE.md rules 1-6)
- services/api/**

## Implements
- [worker-protocol](../specs/worker-protocol.md)
- [licensing](../licensing.md)
- [roadmap › P1 — Photos → CAD (in parallel with M1; ADR-0031, ADR-0032)](../roadmap.md)

## Decisions it follows
- [ADR-0026](../decisions/0026-allow-psf-and-python-licences.md)
- [ADR-0031](../decisions/0031-photos-to-cad-is-core-on-the-pc.md)
- [ADR-0032](../decisions/0032-photos-to-cad-engines-and-licences.md)
- [ADR-0034](../decisions/0034-engine-pack-and-native-library-licences.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `uv run pytest` covers the protocol loop with a no-op worker
- [ ] the licence self-test proves GPL is refused even when listed, and LGPL only for listed packages
- [ ] the Windows CI job builds the installer with the workers folder and a smoke run of the no-op worker
- [ ] `just check` and `just licenses`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- docs/licensing.md item 6
- docs/plan/hardware-test-install.md (what the install now contains)
- (no architecture parts)
