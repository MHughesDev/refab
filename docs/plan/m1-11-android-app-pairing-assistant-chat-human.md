# M1-11 · Android app: pairing, Assistant chat, human-only cards, status strip

**Milestone:** M1 · **Status:** planned · **Depends on:** [M0-03](m0-03-packages-protocol-v0-types-token-schema.md), [M1-07](m1-07-server-foundation-sqlite-printers-settings-files.md), [M1-15](m1-15-a2ui-react-native-renderer-and-refab.md), [M1-16](m1-16-phone-pairing-lan-listener-and-agent.md)

## Goal
The Expo app for the slice, agent-first and local (ADR-0028): pair with the PC by scanning the tray QR code and pin its certificate, the Assistant chat using the A2UI renderer and Refab catalog from M1-15, the human-only cards (approval with bed-clear, secure input, settings, Cancel, Stop Printer, kill switch) whose taps go straight to the PC's API, the printer status strip, uploads, and in-app notifications while open.

## Owns (may create and change)
- apps/mobile/** except apps/mobile/src/a2ui

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/mobile/src/a2ui (M1-15)
- packages/protocol/ts (generated; regenerate, never hand-edit)

## Implements
- [roadmap › M1 — Vertical slice: phone → PC → Ender 3 (USB)](../roadmap.md)
- [product-overview › Agent-first (ADR-0021)](../product-overview.md)
- [safety-policy › Human-only actions](../specs/safety-policy.md)
- [safety-policy › Approval modes](../specs/safety-policy.md)

## Decisions it follows
- [ADR-0014](../decisions/0014-languages-rust-core-python-workers-typescript-ui.md)
- [ADR-0015](../decisions/0015-cloud-signed-approval-tokens-minted-at-start.md)
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0022](../decisions/0022-a2ui-for-agent-rendered-cards.md)
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `join_by_qr_pins_certificate`; `pinned_certificate_mismatch_refuses`; `unpaired_app_shows_only_pairing`
- [ ] Component tests: `approve_disabled_until_bed_clear_checked` when the printer requires it; `stop_and_kill_switch_always_enabled` (also with the model down)
- [ ] `human_only_taps_call_api_not_assistant` (network spy: an Approve, Cancel, Stop, kill-switch, settings or secret tap never produces an A2UI event to the Assistant)
- [ ] `secure_input_value_never_in_chat_or_data_model`
- [ ] `approval_card_content_fetched_from_api_by_id` (agent-supplied values ignored)
- [ ] `status_strip_shows_last_seen_and_both_auto_approve_switches`
- [ ] `degraded_mode_when_assistant_unavailable`
- [ ] `pc_unreachable_says_same_network_needed`
- [ ] API client uses only generated types (`tsc --noEmit` fails on drift)
- [ ] CI builds a debug APK
- [ ] npm licence check passes; third-party notices screen lists A2UI's licence and notice
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`mobile-app`, `app-signin`, `app-chat`, `app-approval`, `app-secure`, `app-settings`, `app-stop`, `app-strip`, `app-pairing`, `app-client`, `app-push`, `app-upload`

## Notes
- Needs the owner before launch: a Google Play developer account (M4).
