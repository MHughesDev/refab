# P1-01 · Photos → CAD specs

**Milestone:** P1 · **Status:** planned · **Depends on:** nothing

## Goal
Write the contract for Photos → CAD before any code (ADR-0031, ADR-0032): the end-to-end flow, the design document schema, the worker protocol, the compute tiers, and the design tools, cards and API. Specs only; no code.

## Owns (may create and change)
- docs/specs/photos-to-cad.md (new: flow, capture guidance and the printed scale card, compute tiers and their detection, reconstruction per tier, mesh cleanup and scaling, intake, modeling, review, approval of a design version, slicing hand-off, errors and retries, limits, what the Assistant says on each tier)
- docs/specs/design-document.md (new: the JSON feature tree, schema version 1: units, sketches, primitives, features, patterns, booleans, references to a scanned mesh, parameters, limits on size and count, how a revision is expressed, how the CAD worker refuses anything outside it, examples for an L-bracket and a knob)
- docs/specs/worker-protocol.md (new: how the server starts a worker run, the request, progress, result and error messages, cancel, time and memory limits, the job folder layout, no network, the engine pack and compute tier inputs, idempotent retries)
- docs/specs/job-lifecycle.md (Design states: revise for P1; design version approval; the hand-off to a print job)
- docs/specs/mcp-tools.md (Design tools: exact inputs and outputs; `slice`; which are served in P1)
- docs/specs/app-socket.md (the capture card, the 3D preview card and the human-only design approval, if one is needed)
- docs/specs/jobs-api.md (design endpoints the app and tools need, if any)
- docs/specs/safety-policy.md (only: the design scope, and that no model-written code runs; nothing else changes)
- docs/specs/app-ui.md (only: the parity table rows for design actions, if the frame gains any)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/mobile/** and apps/bridge/** unless listed (M1-21 and the tray are in flight)
- Safety settings, approval or permission code paths (CLAUDE.md rules 1-6)
- All code
- docs/decisions/** (ask the orchestrator for a new ADR)
- docs/licensing.md (P1-02)

## Implements
- [roadmap › P1 — Photos → CAD (in parallel with M1; ADR-0031, ADR-0032)](../roadmap.md)
- [job-lifecycle › Design states](../specs/job-lifecycle.md)
- [mcp-tools › Design tools (P1, ADR-0031)](../specs/mcp-tools.md)
- [app-socket › Cards](../specs/app-socket.md)
- [safety-policy](../specs/safety-policy.md)

## Decisions it follows
- [ADR-0007](../decisions/0007-job-lifecycle-state-machine-in-postgres.md)
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0022](../decisions/0022-a2ui-for-agent-rendered-cards.md)
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)
- [ADR-0029](../decisions/0029-chat-first-app-with-a-minimal-ui.md)
- [ADR-0031](../decisions/0031-photos-to-cad-is-core-on-the-pc.md)
- [ADR-0032](../decisions/0032-photos-to-cad-engines-and-licences.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `just check` passes (spec text only; schemas_match_spec still passes, or the package names exactly which test the code package must update)
- [ ] every new spec is linked from docs/architecture.md and README.md "Docs"
- [ ] design-document.md has a JSON Schema in a fenced block that validates both examples (checked with a short script run on review)
- [ ] no spec gives an agent a way to approve, change a safety setting, or run code (rules 1 and 6)
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- docs/architecture.md section 4 (designs) when the flow changes
- docs/architecture/page/arch.json texts of the P1 parts if a name or flow changes; rebuild the page
- (no architecture parts)

## Notes
- Keep the existing style: short plain sentences, tables where they help, "draft v0" in the title of new specs.
- Write for the owner's choices: on the PC, AliceVision for photogrammetry, build123d on Open CASCADE, every GPU configuration handled by tiers.
- Where a question needs P1-02's research (licences, what the AliceVision release contains, GPU detection details), write the spec to be independent of the answer, or mark it "to confirm (P1-02)".
