# P1-18 · Photos → CAD wiring: engine.json, the scale card route, the shipped CAD worker, design events

**Milestone:** P1 · **Status:** planned · **Depends on:** [P1-06](p1-06-photogrammetry-worker-alicevision.md), [P1-08](p1-08-cad-worker-the-design-document-on.md), [P1-09](p1-09-designs-in-the-server-state-machine.md), [P1-15](p1-15-build-the-engine-pack-and-the.md)

## Goal
Close the gaps the P1 packages left between them, so a real install can run Photos → CAD end to end: the engine pack writes `engine.json` as photos-to-cad.md describes it (build, programs_dir, pipelines per tier, CUDA minimums) and the server and worker read the same file; the server serves `GET /v1/scale-card.pdf?paper=a4|letter` from the committed PDFs; the Windows worker pack installs build123d and Refab's own OCP wheel (P1-15), never the PyPI OCP wheel; design notification events (photos needed, ready for intake, version built, approved, failed) and the paced `design.progress` reach the app socket; a GPU-failure CPU retry drops the full-pipeline image size; deleting a project removes its design rows; docs/licensing.md lists CCTag's cctag3.txt and the CAD worker's packages.

## Owns (may create and change)
- tools/engine-pack/** (assemble.py writes engine.json; pack.toml)
- services/workers/packaging/** (package.py, runtime.toml)
- services/api/src/designs/**, services/api/src/workers/**, services/api/src/projects/** (only: delete removes design rows), services/api/src/notifications/** (design events), the scale-card route block in services/api/src/http/**
- services/api/tests/**
- docs/licensing.md
- docs/specs/photos-to-cad.md, worker-protocol.md, jobs-api.md, app-socket.md (as built)
- .github/workflows/engine-pack.yml (only to hand the OCP wheel to the worker pack)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/mobile/** and apps/bridge/** unless listed (M1-21 and the tray are in flight)
- Safety settings, approval or permission code paths (CLAUDE.md rules 1-6)
- services/api/src/assistant/** and services/api/src/settings/** (M1-32)
- services/workers/src/** (the workers themselves are done; report a gap)

## Implements
- [photos-to-cad](../specs/photos-to-cad.md)
- [worker-protocol](../specs/worker-protocol.md)
- [jobs-api › Designs](../specs/jobs-api.md)
- [app-socket](../specs/app-socket.md)
- [licensing](../licensing.md)

## Decisions it follows
- [ADR-0031](../decisions/0031-photos-to-cad-is-core-on-the-pc.md)
- [ADR-0032](../decisions/0032-photos-to-cad-engines-and-licences.md)
- [ADR-0034](../decisions/0034-engine-pack-and-native-library-licences.md)
- [ADR-0039](../decisions/0039-notice-only-licences-for-worker-python-packages.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `engine_json_written_and_read_the_same`
- [ ] `scale_card_pdf_served_for_a4_and_letter`
- [ ] `worker_pack_has_build123d_and_our_ocp_not_pypi_ocp`
- [ ] `design_events_reach_the_app_socket_paced`
- [ ] `cpu_retry_drops_the_full_image_size`
- [ ] `deleting_a_project_removes_its_designs`
- [ ] `just check` and `just licenses`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- photos-to-cad.md
- licensing.md
- (no architecture parts)
