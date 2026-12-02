# ML-03 · App: connect to the cloud or a local server

**Milestone:** ML · **Status:** planned · **Depends on:** [M1-11](m1-11-android-app-assistant-chat-human-only.md), [ML-02](ml-02-local-identity-lan-listener-and-qr.md)

## Goal
The Android app joins a local server by scanning the tray QR code, pins its certificate, and shows plainly which server it uses and that push notifications are off in local mode.

## Owns (may create and change)
- apps/mobile/src/server/**
- apps/mobile/src/onboarding (join screen only)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/mobile/src/a2ui

## Implements
- [architecture › Local server mode (ADR-0027)](../architecture.md)

## Decisions it follows
- [ADR-0014](../decisions/0014-languages-rust-core-python-workers-typescript-ui.md)
- [ADR-0027](../decisions/0027-local-server-mode-on-the-control-pc.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `join_by_qr_pins_certificate`
- [ ] `pinned_certificate_mismatch_refuses`
- [ ] `local_mode_shows_no_push_notice`
- [ ] `human_only_cards_call_the_local_api`
- [ ] npm licence check passes
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- (no architecture parts)
