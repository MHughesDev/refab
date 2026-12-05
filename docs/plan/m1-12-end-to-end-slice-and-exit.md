# M1-12 · End-to-end slice and exit criteria

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-05](m1-05-bridge-core-printers-jobs-cache-settings.md), [M1-06](m1-06-tray-app-tauri-bridge-host-server.md), [M1-08](m1-08-device-hub.md), [M1-10](m1-10-print-jobs-approvals-and-tokens-notifications.md), [M1-11](m1-11-android-app-pairing-assistant-chat-human.md), [M1-14](m1-14-refab-assistant-minimal-claude-api.md), [M1-16](m1-16-phone-pairing-lan-listener-and-agent.md), [M1-17](m1-17-single-install-adapt-config-and-policy.md)

## Goal
Prove the M1 exit criteria end to end in CI with the real server, SQLite, hub and bridge core against the fake Marlin device, then on the real Ender 3 with a paired phone on the same Wi-Fi.

## Owns (may create and change)
- tests/e2e/**
- docs/plan/hardware-checklist-ender3.md (results section)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- Production code (file fixes as follow-up packages)

## Implements
- [roadmap › M1 — Vertical slice: phone → PC → Ender 3 (USB)](../roadmap.md)
- [architecture › 4. Key flows](../architecture.md)

## Decisions it follows
- [ADR-0003](../decisions/0003-commands-expire-and-are-idempotent.md)
- [ADR-0005](../decisions/0005-three-layer-safety-enforcement.md)
- [ADR-0015](../decisions/0015-cloud-signed-approval-tokens-minted-at-start.md)
- [ADR-0016](../decisions/0016-command-lifetime-bounds-and-persistent-dedupe.md)
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `e2e_assistant_prints_cube_after_approval_card` (scripted app client, scripted model)
- [ ] `e2e_assistant_cannot_approve_change_settings_or_see_secret`
- [ ] `e2e_kill_switch_cancels_and_holds`
- [ ] `e2e_network_pull_mid_print_continues`
- [ ] `e2e_server_restart_mid_print_continues`
- [ ] `e2e_expired_start_rejected`
- [ ] `e2e_duplicate_start_rejected`
- [ ] `e2e_bed_clear_required`
- [ ] `e2e_emergency_stop`
- [ ] `e2e_unpaired_phone_gets_nothing`
- [ ] `e2e_no_public_listener`
- [ ] Owner runs the hardware checklist on the real Ender 3; results recorded
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- roadmap.md: M1 marked done when all pass
- (no architecture parts)

## Notes
- Needs the owner: the real Ender 3 and the Windows PC.
