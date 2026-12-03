# M3-01 · The MCP server: stdio and loopback HTTP over the tool layer

**Milestone:** M3 · **Status:** planned · **Depends on:** [M1-13](m1-13-tool-layer-one-set-of-agent.md), [M1-29](m1-29-specs-choosing-the-assistant-s-model.md)

## Goal
The local MCP server of `mcp-tools.md` (rmcp, ADR-0024), so Claude Code, Claude Desktop and any MCP client on the PC use Refab with a grant made in the tray (ADR-0028, ADR-0038). First, in its own commit, specify what M1-29 found unspecified in `mcp-tools.md`: the Streamable HTTP endpoint on 127.0.0.1 only (path, bearer grant token, origin and host checks), and the stdio launcher an agent starts (`refab-api mcp`, the token from `REFAB_AGENT_TOKEN`), which proxies to the running server over loopback and never opens the database itself. Then build it: tools listed and called through `tools::registry()` and `tools::call` only (no logic in the adapter), the grant checked on every call, the kill switch suspending it at once, human-only tools absent, secrets never in results, the activity log naming the grant.

## Owns (may create and change)
- services/api/src/mcp/** (new)
- services/api/src/main.rs and app.rs (the `mcp` subcommand and wiring only)
- services/api/src/http/** (the MCP route block only)
- services/api/Cargo.toml (rmcp at the version ADR-0024 names or newer, Apache-2.0)
- docs/specs/mcp-tools.md (the transport section)
- tests/e2e/** (an MCP client test only)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- services/api/src/tools/** (read only: the registry is the contract)
- services/api/crates/policy/**
- apps/**

## Implements
- [mcp-tools](../specs/mcp-tools.md)
- [safety-policy › Phone pairing and agent credentials](../specs/safety-policy.md)
- [desktop-app](../specs/desktop-app.md)

## Decisions it follows
- [ADR-0012](../decisions/0012-mcp-as-thin-layer.md)
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0024](../decisions/0024-rmcp-for-the-mcp-server.md)
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)
- [ADR-0038](../decisions/0038-choose-the-assistant-model-provider.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `mcp_lists_exactly_the_registry`
- [ ] `mcp_call_goes_through_tools_call_with_the_grant`
- [ ] `mcp_refuses_without_or_with_a_revoked_token`
- [ ] `mcp_http_listens_only_on_loopback` (never the local-network listener)
- [ ] `mcp_kill_switch_suspends_mid_session`
- [ ] `stdio_launcher_proxies_and_never_opens_the_database`
- [ ] `no_human_only_tool_or_secret_over_mcp`
- [ ] `e2e_mcp_agent_queues_and_requests_print_but_cannot_approve`
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- mcp-tools.md
- README (how to connect an agent)
- (no architecture parts)

## Notes
- ADR-0024 chose rmcp; confirm its current version and licence from crates.io metadata and pin it.
- Remote connectors (claude.ai web, ChatGPT) stay out of scope: nothing listens beyond 127.0.0.1 for MCP (rule 4).
