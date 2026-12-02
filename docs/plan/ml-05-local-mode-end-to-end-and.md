# ML-05 · Local mode end to end and exit

**Milestone:** ML · **Status:** planned · **Depends on:** [ML-01](ml-01-local-server-host-in-the-bridge.md), [ML-02](ml-02-local-identity-lan-listener-and-qr.md), [ML-03](ml-03-app-connect-to-the-cloud-or.md), [ML-04](ml-04-slicing-with-the-slicer-the-user.md), [M1-12](m1-12-end-to-end-slice-and-exit.md)

## Goal
Prove the ML exit criteria: with the Refab cloud blocked the cube prints through the Assistant; with no internet a queued print is approved and runs and Cancel, Stop and the kill switch work; nothing listens on a public interface.

## Owns (may create and change)
- tests/e2e/local/**

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- Production code (file fixes as follow-up packages)

## Implements
- [roadmap › ML — Local server mode (ADR-0027)](../roadmap.md)
- [architecture › Local server mode (ADR-0027)](../architecture.md)

## Decisions it follows
- [ADR-0005](../decisions/0005-three-layer-safety-enforcement.md)
- [ADR-0027](../decisions/0027-local-server-mode-on-the-control-pc.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `e2e_local_prints_cube_with_cloud_blocked`
- [ ] `e2e_local_no_internet_queued_print_approved_runs`
- [ ] `e2e_local_stop_cancel_kill_switch_offline`
- [ ] `e2e_local_no_public_listener`
- [ ] `e2e_local_gate_rejects_expired_start`
- [ ] Owner runs it on the real PC and Ender 3
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- roadmap.md: ML marked done when all pass
- (no architecture parts)

## Notes
- Needs the owner: the Windows PC on their home network.
