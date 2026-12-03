# M1-32 · Assistant settings from the chat: proposals and the assistant card

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-30](m1-30-server-model-providers-openai-compatible-none.md), [M1-31](m1-31-app-settings-assistant-with-the-provider.md), [M1-27](m1-27-app-the-logbook-log-a-change.md), [W-06](w-06-windows-app-the-assistant-chat-with.md)

## Goal
Close the chat paths ADR-0038 and app-socket.md "Settings" and "Proposals" describe, which M1-30 and M1-31 left out: an agent proposes `assistant.*` keys with `request_settings_change` and no `printer_id` (an install-scope proposal; a key is never proposed and is dropped), the person saves it with `PATCH /v1/assistant/settings` carrying `proposal_id` (today refused as an unknown field), and the `SettingsCard` gains the `assistant` section with `Check connection` as the human-only renderer function `checkAssistantConnection`, on the phone and in the Windows window.

## Owns (may create and change)
- services/api/src/assistant/** (settings PATCH with proposal_id; cards.rs rows and HUMAN_ONLY_FUNCTIONS)
- services/api/src/settings/** and services/api/src/fleet/** (install-scope proposals for assistant.* keys only)
- services/api/src/tools/** (request_settings_change for assistant.* keys)
- apps/mobile/src/a2ui/** (catalog: SettingsCard section `assistant`, `checkAssistantConnection`; the card's views)
- apps/mobile/test/**
- packages/client/** (proposal reader for the install scope, if needed)
- apps/bridge/ui/src/assistant/** and apps/bridge/ui/test/** (the window's SettingsCard views)
- docs/specs/app-socket.md, mcp-tools.md, app-ui.md (as built)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- Safety settings and the approval mode (rule 6: an agent can propose only assistant.* keys here, never save them)
- apps/bridge/ui pages other than the Assistant's cards (W-04)

## Implements
- [app-socket › Settings](../specs/app-socket.md)
- [app-socket › Cards](../specs/app-socket.md)
- [mcp-tools](../specs/mcp-tools.md)
- [printers-api › Proposal](../specs/printers-api.md)
- [configuration](../specs/configuration.md)

## Decisions it follows
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0022](../decisions/0022-a2ui-for-agent-rendered-cards.md)
- [ADR-0037](../decisions/0037-assistant-sets-up-printers-and-keeps-a-logbook.md)
- [ADR-0038](../decisions/0038-choose-the-assistant-model-provider.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `assistant_keys_proposed_never_saved_by_an_agent`
- [ ] `proposal_never_carries_a_key`
- [ ] `patch_with_proposal_id_saves_and_closes_it`
- [ ] `check_connection_only_from_a_press`
- [ ] `human_only_lists_match_the_app_catalog` (server) and the window's refused-names test still pass
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- app-socket.md
- app-ui.md (parity rows)
- (no architecture parts)
