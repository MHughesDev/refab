# M1-28 · The set-up guide library

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-25](m1-25-specs-the-assistant-as-set-up.md)

## Goal
Write the set-up guides of `docs/specs/setup-guides.md` (ADR-0037) in our own words under MIT, citing sources by link: first set-up and levelling for each supported firmware and family, nozzle and hotend swaps, e-steps and flow, PID tuning, first layer, bed surfaces, material temperatures, common faults step by step; and the search the tools use (a small offline index shipped with the server).

## Owns (may create and change)
- docs/guides/** (new: the guides, Markdown)
- services/api/src/guides/** (new: the index and the two tools)
- services/api/src/tools/** (registering the two tools)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/**
- services/api/crates/policy/**

## Implements
- `setup-guides.md` (new, written by P1-01)
- [mcp-tools](../specs/mcp-tools.md)

## Decisions it follows
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0030](../decisions/0030-open-source-under-mit.md)
- [ADR-0037](../decisions/0037-assistant-sets-up-printers-and-keeps-a-logbook.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `every_guide_has_title_applies_to_and_sources`
- [ ] `search_finds_levelling_for_ender3`
- [ ] `no_guide_tells_the_agent_to_bypass_a_safety_check` (a scan for raw G-code steps outside the allowed routines)
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- setup-guides.md (coverage list as built)
- (no architecture parts)

## Notes
- Never copy text from wikis or manuals (licences such as CC BY-SA or all rights reserved); write it fresh and link the source.
- Where a step heats or moves the printer, the guide says the person does it on the printer, or names the Refab tool that asks for approval.
