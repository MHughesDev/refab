# W-07 · Optional: a one-click Claude Desktop extension

**Milestone:** W · **Status:** planned · **Depends on:** [W-04](w-04-windows-app-jobs-activity-phones-agents.md)

## Goal
ADR-0038: from Phones & agents, `Add to Claude Desktop` makes a grant and saves a Claude Desktop extension (`.mcpb`) that starts Refab's stdio MCP server; Claude Desktop asks for the token in its own secure field, so the file holds no secret. Confirm the current extension format first and spec it in `desktop-app.md`; if the format cannot keep the token out of the file, stop and report.

## Owns (may create and change)
- apps/bridge/src-tauri/src/** (making the extension file)
- apps/bridge/ui/** (the button on Phones & agents)
- docs/specs/desktop-app.md (as built)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- Safety settings, approval or permission code paths in the server or the bridge gate (CLAUDE.md rules 1-6)
- services/**
- apps/mobile/**
- apps/bridge/crates/**

## Implements
- [desktop-app](../specs/desktop-app.md)
- [mcp-tools](../specs/mcp-tools.md)
- [safety-policy › Phone pairing and agent credentials](../specs/safety-policy.md)

## Decisions it follows
- [ADR-0024](../decisions/0024-rmcp-for-the-mcp-server.md)
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)
- [ADR-0038](../decisions/0038-choose-the-assistant-model-provider.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `extension_file_holds_no_secret`
- [ ] `extension_starts_stdio_server_with_entered_token`
- [ ] `add_to_claude_desktop_is_tray_only`
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- desktop-app.md
- (no architecture parts)
