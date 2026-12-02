# M1-18 · Manual controls: pause, heat and home

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-10](m1-10-print-jobs-approvals-and-tokens-notifications.md), [M1-11](m1-11-android-app-pairing-assistant-chat-human.md), [M1-13](m1-13-tool-layer-one-set-of-agent.md)

## Goal
Give a person (paired phone, tray) and an agent with the control scope the stop-direction and manual controls the hardware checklist needs: pause a print, resume it (already built), set a heater target, and home axes. The bridge, the protocol and the policy already support them (`job.pause`, `printer.set_temperature`, `printer.home`; action classes Control and HeatMove); this package adds the server routes and services, the four control tools, and the app buttons.

## Owns (may create and change)
- docs/specs/jobs-api.md (pause route and the printer control routes)
- docs/specs/mcp-tools.md ("Slice tools: schemas", the control tools only)
- services/api/src/jobs/** (pause)
- services/api/src/fleet/** (set temperature, home)
- services/api/src/http/mod.rs (one block of routes)
- services/api/src/tools/** (pause_job, resume_job, set_temperature, home)
- apps/mobile/src/ui/**, apps/mobile/src/api/**, apps/mobile/test/**

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/bridge/** (the bridge already handles these commands)
- services/api/crates/policy/** (already decides them)
- packages/protocol/**
- tests/e2e/** (M1-12)

## Implements
- [mcp-tools › Tools](../specs/mcp-tools.md)
- [safety-policy › Action classes](../specs/safety-policy.md)
- [bridge-hub-protocol › Server → bridge](../specs/bridge-hub-protocol.md)

## Decisions it follows
- [ADR-0005](../decisions/0005-three-layer-safety-enforcement.md)
- [ADR-0012](../decisions/0012-mcp-as-thin-layer.md)
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `person_pauses_print`
- [ ] `pause_needs_printing_job`
- [ ] `set_temperature_within_cap_only`
- [ ] `set_temperature_refused_while_printing`
- [ ] `home_needs_idle_or_paused`
- [ ] `heat_and_move_off_in_allowed_remote_actions_refused`
- [ ] `agent_control_tools_need_control_scope`
- [ ] `agent_fault_resume_needs_human`
- [ ] `kill_switch_refuses_agent_heat_and_home`
- [ ] `tool_registry_is_stable` updated with the four tools
- [ ] app tests: Pause/Resume shown only while printing/paused; heat and home shown only while idle or paused; a refusal shows its reason
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- jobs-api.md and mcp-tools.md in the same change
- (no architecture parts)
