# ML-04 · Slicing with the slicer the user installed

**Milestone:** ML · **Status:** planned · **Depends on:** [M1-10](m1-10-print-jobs-approvals-and-tokens-notifications.md)

## Goal
In local mode, find an OrcaSlicer or PrusaSlicer the user installed, slice through its command line unmodified as a separate process, and report "needs cloud mode" for tools that only the cloud can do (Photos → CAD).

## Owns (may create and change)
- services/api/src/slicing/local/**

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- services/workers

## Implements
- [architecture › Local server mode (ADR-0027)](../architecture.md)
- [licensing › Planned dependencies](../licensing.md)

## Decisions it follows
- [ADR-0027](../decisions/0027-local-server-mode-on-the-control-pc.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `finds_installed_slicer_or_reports_none`
- [ ] `slices_via_cli_with_fixture_binary` (a fake CLI in tests)
- [ ] `never_downloads_or_bundles_a_slicer`
- [ ] `cloud_only_tools_say_needs_cloud_mode`
- [ ] `just check` passes
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- licensing.md: the legal check on calling a user-installed AGPL slicer recorded
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`lm-slicer`
