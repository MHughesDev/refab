# M1-26 · Server: set-up changes by the Assistant, proposals, and the logbook

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-25](m1-25-specs-the-assistant-as-set-up.md), [M1-22](m1-22-printer-profile-detect-report-and-store.md)

## Goal
Build M1-25's specs in the server: the key classes in the config schema and policy (`decide_settings_change` lets an agent write only set-up keys, with history, the reason and the person's Undo); `update_printer_setup`; `request_settings_change` placing the filled-in human-only `SettingsCard`; the logbook store and routes; `log_printer_event` and `get_printer_log`; detected events from capability reports (firmware, mesh, probe, steps, limits, port, power cycle, runout) with the `Did you…?` confirmation; maintenance counters; the auto-approve confirmation rule.

## Owns (may create and change)
- packages/config-schema/src/** (classes)
- services/api/crates/policy/** (settings class rule; the confirmation rule, with a unit test per rule)
- services/api/src/fleet/** (logbook, detected events)
- services/api/src/tools/** (the four tools)
- services/api/src/http/** (logbook routes)
- services/api/migrations/** (logbook table)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/**
- packages/protocol/** unless the spec adds a message

## Implements
- [printer-logbook](../specs/printer-logbook.md)
- [configuration](../specs/configuration.md)
- [mcp-tools](../specs/mcp-tools.md)
- [safety-policy](../specs/safety-policy.md)

## Decisions it follows
- [ADR-0005](../decisions/0005-three-layer-safety-enforcement.md)
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0033](../decisions/0033-saved-projects-and-detected-printer-profiles.md)
- [ADR-0037](../decisions/0037-assistant-sets-up-printers-and-keeps-a-logbook.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `agent_writes_setup_key_with_history_and_reason`
- [ ] `agent_cannot_write_any_safety_key` (one test per safety key, from the class table)
- [ ] `person_undoes_agent_change`
- [ ] `request_settings_change_places_prefilled_card_and_changes_nothing`
- [ ] `secret_never_proposed`
- [ ] `auto_approve_needs_person_confirmation_of_agent_set_nozzle_and_material`
- [ ] `detected_mesh_change_logged_with_did_you_question`
- [ ] `log_printer_event_and_get_printer_log_round_trip`
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- the specs if the build shows a gap
- (no architecture parts)
