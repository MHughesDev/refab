# M1-20 · Chat tools for printers: scan and add

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-13](m1-13-tool-layer-one-set-of-agent.md), [M1-14](m1-14-refab-assistant-minimal-claude-api.md), [M1-19](m1-19-add-a-usb-printer-from-the.md)

## Goal
Close the one gap between the app's frame and the chat (ADR-0029, parity rule): an agent, the Refab Assistant included, can find USB printers and add one. Add the `scan_for_printers` and `add_printer` tools (scope `prepare`) over the existing fleet services, with the agent-add rules of `printers-api.md` ("An agent adding a found printer": USB only, no access code, `always_ask`, no machine profile, no settings change), and make the Assistant place the human-only `SettingsCard` with the new `machine_profile` section after an add, and for a refused `machine.*` or `identity.*` settings change.

## Owns (may create and change)
- services/api/src/tools/** (the two tools, their schemas in schemas.json, their tests)
- services/api/src/fleet/** (the agent add path in the add service and discovery; a person's routes keep their behavior)
- services/api/src/assistant/cards.rs and services/api/src/assistant/tests/**
- docs/specs/mcp-tools.md, docs/specs/printers-api.md, docs/specs/app-socket.md (only the sections named in "Specs")

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/** (the app's catalog and SettingsCard are M1-21)
- packages/protocol/**
- services/api/crates/policy/**
- services/api/src/jobs/**
- services/api/src/http/** (the person's routes do not change)
- tests/e2e/**

## Implements
- [mcp-tools › Tools](../specs/mcp-tools.md)
- [printers-api › Finding printers](../specs/printers-api.md)
- [printers-api › Printers](../specs/printers-api.md)
- [printers-api › Machine profiles](../specs/printers-api.md)
- [app-socket › Cards](../specs/app-socket.md)
- [app-ui › Parity with the chat](../specs/app-ui.md)

## Decisions it follows
- [ADR-0012](../decisions/0012-mcp-as-thin-layer.md)
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0022](../decisions/0022-a2ui-for-agent-rendered-cards.md)
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)
- [ADR-0029](../decisions/0029-chat-first-app-with-a-minimal-ui.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `scan_for_printers_needs_prepare_scope`
- [ ] `scan_for_printers_returns_found_and_note`
- [ ] `agent_add_printer_usb_only`
- [ ] `agent_add_printer_never_takes_an_access_code`
- [ ] `agent_added_printer_is_always_ask_with_no_profile`
- [ ] `agent_add_printer_not_seen_now_is_not_found`
- [ ] `agent_add_printer_already_added_is_conflict`
- [ ] `agent_add_printer_suspended_by_kill_switch`
- [ ] `agent_add_printer_logged_with_the_agent`
- [ ] `add_printer_places_machine_profile_card`
- [ ] `settings_refused_for_machine_key_places_machine_profile_card`
- [ ] `tool_registry_is_stable` and the spec tool table updated with the two tools
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- mcp-tools.md, printers-api.md and app-socket.md in the same change when the work shows they need it
- (no architecture parts)

## Notes
- The new printer is added to no grant's printer allow-list: an agent whose grant lists printers does not see it until a person adds it there (say so in the tool result).
- The `machine_profile` section is new in the catalog (M1-21 adds it to the app). Place it from the server exactly like `safety_limits`, by `printerId` and `section` only.
