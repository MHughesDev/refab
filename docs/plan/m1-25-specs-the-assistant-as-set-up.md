# M1-25 · Specs: the Assistant as set-up helper, and the printer logbook

**Milestone:** M1 · **Status:** planned · **Depends on:** nothing

## Goal
Write the contract for ADR-0037 before any code: the class of every settings key (set-up, which the Assistant may change, or safety and permission, which only the person may), the new `assistant` owner and its history, undo and source marks; the tools `update_printer_setup`, `log_printer_event`, `get_printer_log`, `search_setup_guides`, `read_setup_guide` with exact JSON schemas, and `request_settings_change` placing a filled-in `SettingsCard` (now vs proposed, the reason; `Not now` discards); the printer logbook (entry kinds, sources, detected events and the `Did you…?` confirmation, counters, who may edit or delete, retention, API routes for the person); the policy rule that under auto_approve an agent-set value the policy relies on needs a person's confirmation; the logbook and Undo on the phone's printer page and in the Windows app. Specs only; no code.

## Owns (may create and change)
- docs/specs/printer-logbook.md (new)
- docs/specs/configuration.md (key classes; the `assistant` owner)
- docs/specs/mcp-tools.md (the five tools; `request_settings_change`)
- docs/specs/safety-policy.md (only: the classes and the auto-approve confirmation rule; rule 6 unchanged)
- docs/specs/app-socket.md (the `SettingsCard` proposal)
- docs/specs/printers-api.md (logbook routes; confirming a value)
- docs/specs/app-ui.md and docs/specs/desktop-app.md (Logbook, Log a change, Undo, the proposal; parity rows)
- docs/specs/setup-guides.md (new: the library's format, coverage list, how guides are written, licensed and cited, how the tools search them)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- all code
- docs/decisions/**

## Implements
- [0037-assistant-sets-up-printers-and-keeps-a-logbook](../decisions/0037-assistant-sets-up-printers-and-keeps-a-logbook.md)
- [configuration](../specs/configuration.md)
- [mcp-tools](../specs/mcp-tools.md)
- [safety-policy](../specs/safety-policy.md)

## Decisions it follows
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0022](../decisions/0022-a2ui-for-agent-rendered-cards.md)
- [ADR-0029](../decisions/0029-chat-first-app-with-a-minimal-ui.md)
- [ADR-0033](../decisions/0033-saved-projects-and-detected-printer-profiles.md)
- [ADR-0035](../decisions/0035-windows-app-is-the-full-control-centre.md)
- [ADR-0037](../decisions/0037-assistant-sets-up-printers-and-keeps-a-logbook.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] every key in configuration.md has exactly one class; a table lists them
- [ ] every new tool has a JSON schema in mcp-tools.md that parses (the schemas test still passes)
- [ ] the parity tables name a chat path for every new frame and window action
- [ ] no change weakens rule 6: a reviewer can find, for each safety key, that only a person's tap writes it
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- README specs list
- (no architecture parts)

## Notes
- M1-22 is editing printers-api.md, configuration.md (Printer keys) and mcp-tools.md (one row) in parallel: put your changes in new sections or clearly separate edits; the orchestrator merges.
- When unsure whether a key is safety, it is safety. Start/end G-code, the slicer path and anything that picks a program to run are safety.
