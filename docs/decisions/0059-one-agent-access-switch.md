# One agent-access switch: Limited or Full

## Status
Accepted (2026-12-05), by the owner's decision: "I only want there to be one toggle where it's limited or full access. The user should only be able to choose between those two scenarios. That should control the MCP server of what's exposed." Amends ADR-0012/0021 (grants carry their own scopes and printer list), ADR-0038 and W-07 ("Add to Claude Desktop" makes a grant with chosen scopes), and ADR-0057 (the local grant's fixed scopes). CLAUDE.md rules 1–6 are unchanged.

## Context and Problem Statement
Today each agent grant has six scope checkboxes, a printer allow-list, a one-time token to copy, "Set up" tabs, "New token", and W-07's `.mcpb` flow. The defaults disagree (new grants: `view` only; Claude on this PC: no `control`; the Refab Assistant: everything but `raw_gcode`). `raw_gcode` is a scope with no tool. A person cannot tell what an agent may do.

## Decision Outcome
**One install-wide setting, `agents.access`: `limited` or `full`, default `full`.** It is the only access choice a person makes, it applies to every agent (Claude on this PC, the Refab Assistant, any other connected app) and it decides which MCP tools are listed and callable.
- **Full** = `view, design, prepare, print, control`: everything Refab's tools offer. Asking for a print, heating, homing, pausing and cancelling still go through the approval rules, bed-clear and the bridge's gate (rules 1–3); nothing about approvals, auto-approve, Stop or the kill switch changes, and none of them is ever a tool (rule 6).
- **Limited** = `view, design, prepare`: look, design, slice and queue; no tool that asks a printer to act.
- `tools/list` lists only the tools the level allows; a call outside it answers `scope_missing` as today. The kill switch still leaves `view` only.
- **The switch is human-only**: the Windows app (Phones & agents, "Agent access: Limited · Full") and the phone's Settings (a human-only SettingsCard). Never a tool, never through an agent, `403 human_only` for agents, logged in the activity log.
- **Grants keep only identity**: a name, a token and Revoke. Their per-grant scopes and printer lists are gone (every agent reaches every printer; the level and the approvals are the limit). A database migration drops the stored scopes; the API ignores `scopes`/`printers` in old requests. `raw_gcode` is removed from the scope enum (no tool sends raw G-code; the bridge still blocks it, rule 3).
- **Connecting another app** is one button, "Connect another app", which makes a grant and shows one ready-to-paste block (the command or JSON with its token) with Copy. W-07's "Add to Claude Desktop" and the per-grant "Set up"/"New token" are removed: Claude Desktop and Claude Code are connected automatically (ADR-0057).
- `auto_approve.allowed_agents` stays as it is (a per-printer safety setting, empty by default).

### Consequences
- Good: one choice, visible in one place, that matches what the MCP server exposes.
- Good: Claude on this PC can pause or cancel its own job under Full (stopping is the safe direction).
- Bad: no per-agent or per-printer limits. Accepted: approvals and the gate bound every physical action; a person who wants less picks Limited or revokes an agent.

## More Information
`docs/specs/mcp-tools.md` (scopes), `configuration.md` (`agents.access`, Agent grants), `desktop-app.md` (Phones & agents), `app-ui.md` (Settings), `safety-policy.md` (agents). Work package W-10.
