# W-10 · One agent-access switch: Limited or Full

**Milestone:** W · **Status:** to do · **Depends on:** ADR-0059

## Goal
Build ADR-0059 exactly. Read CLAUDE.md, ADR-0012, 0021, 0038, 0057, 0059, `docs/specs/mcp-tools.md`, `configuration.md` ("Agent grants"), `desktop-app.md` (Phones & agents), `app-ui.md` (Settings), `safety-policy.md` (agents, auto-approve). Specs first, in their own commit.

1. **Config/protocol:** `agents.access` (`limited` | `full`, default `full`), human-only. In `packages/config-schema/src/grant.rs` remove `raw_gcode` and per-grant `scopes`/`printers` from what decides access; `effective_scopes(level, revoked, kill_switch)`: Full = view, design, prepare, print, control; Limited = view, design, prepare; kill switch = view; revoked = none. Regenerate schemas (`just schema`, which also regenerates the workers' Python models).
2. **Server (`services/api`):** migration `0017_agent_access.sql` (the level; drop or ignore grant scopes/printers; the local grant and the Assistant grant follow the level). Every scope check (tool dispatch `tools/mod.rs`, the services' second checks, `policy/engine.rs` `check_scopes`) uses the level. Every agent reaches every printer (`principal.rs` `reaches`). `tools/list` lists only allowed tools, and the list changes for a connected client when the level changes (send `notifications/tools/list_changed` if the MCP layer supports it). Routes: `GET/PUT /v1/agents/access` — `PUT` human-only (`403 human_only` for agents), allowed from the tray and a paired phone, logged; never a tool. `POST /v1/grants` takes only `name` (ignore old fields); remove `New token` for grants only if trivial, otherwise keep the route but drop it from the UI. `auto_approve.allowed_agents` unchanged.
3. **Windows app (`apps/bridge/ui`, `src-tauri` command list):** Phones & agents › **Agent access**: two-option segmented control "Limited · Full" with one plain sentence each ("Agents can look, design and prepare prints." / "Agents can also ask to print and control printers. You still approve every print."), a press, human-only. Agents list: name, last used, Revoke. One "Connect another app" button → makes a grant (name defaults "Another app") and shows one block to paste (the `claude mcp add …` command and the JSON) with Copy, once. Remove the scopes/printers form, "Set up" tabs, "New token", and W-07 "Add to Claude Desktop" (component, command, tests, spec text). Claude on this PC keeps its on/off switch.
4. **Phone (`apps/mobile`):** Settings › "Agent access" human-only SettingsCard with the same two options.
5. **Tests:** level → scopes for each case; `tools/list` per level; Limited refuses `request_print`/`set_temperature` with `scope_missing`; the kill switch → view; agents can't change the level (MCP has no such tool; route 403); old grant requests with `scopes` still work and are ignored; every agent reaches every printer; UI tests for the switch, Connect another app, and that W-07 and the scope form are gone; phone card test. Update existing tests that relied on per-grant scopes — never delete a safety test; adapt it to the level.

## Owns
- packages/config-schema/**, packages/protocol/** (only if grant types live there), services/api/** for grants, auth, tools, mcp, policy, principal, migrations 0017
- apps/bridge/ui: Grants.tsx, AgentSetup.tsx, AddToClaudeDesktop.tsx, ClaudeOnThisPc.tsx, new AgentAccess.tsx, `ConnectionsPage` in pages/Other.tsx only; src-tauri command list entries for grants/W-07
- apps/mobile: a new AgentAccess card and its line in Settings.ts
- docs/specs/mcp-tools.md, configuration.md ("Agent grants", `agents.access`), desktop-app.md (Phones & agents only), app-ui.md (Settings › Agent access), safety-policy.md (agent scopes)

## Must not touch
- Accepted ADRs, CLAUDE.md; approvals, bed-clear, the bridge gate, auto-approve rules, kill switch behaviour, Stop
- W-11's areas (Settings page other than nothing, updates, backups, scan engine, slicer, remote link, pairing, auto-add, Assistant settings)

## Done when (proof)
- [ ] `cargo test` for touched crates, clippy -D warnings, fmt, `just schema` clean diff, UI and mobile tests pass (name the new ones)
