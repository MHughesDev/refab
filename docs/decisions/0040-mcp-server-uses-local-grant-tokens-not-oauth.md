# The MCP server uses the tray's local grant tokens, not OAuth

## Status
Accepted (2026-12-03). Supersedes the OAuth part of ADR-0024 (the `/.well-known/oauth-protected-resource` document, JWKS validation against an identity provider). ADR-0024's choice of rmcp stands. Follows from ADR-0028 (no accounts, no identity provider) and ADR-0038 (agents on the PC connect through MCP).

## Context and Problem Statement
ADR-0024 was written when Refab had accounts and a hosted MCP endpoint, so it planned an OAuth 2.1 resource server that checks bearer tokens against an identity provider's keys. ADR-0028 removed accounts and the cloud: there is no identity provider, and the MCP server serves only agents on the same PC (rule 4). M3-01 built the MCP server. How should an agent prove it may use it?

## Decision Drivers
- No accounts and no Refab server (ADR-0028); nothing to sign in to.
- Rule 4: the MCP endpoint is reachable only on this PC.
- Rule 5: tokens are secrets, never logged.
- Rule 6: what an agent may do is decided by a grant the person made, with scopes, revocable, under the kill switch.
- One tool layer (ADR-0012, ADR-0021): the MCP adapter has no rules of its own.

## Considered Options
1. **The agent grant tokens the person creates in the tray** (ADR-0028), sent as a bearer token. (chosen)
2. A local OAuth 2.1 authorization server inside Refab, for clients that expect OAuth discovery.
3. OAuth against an outside identity provider, as ADR-0024 planned.

## Decision Outcome
Chosen: option 1.
- **HTTP** (`http://127.0.0.1:{port}/v1/mcp`, Streamable HTTP, stateless): the `Authorization: Bearer` header carries a grant token. Before any message is read, the server checks `Host` (loopback names only), `Origin` (when present, it must match `Host`, against DNS rebinding from a browser), and the token (from a loopback peer; unknown, rotated or revoked tokens answer `401` with `WWW-Authenticate: Bearer`; the tray's own credential answers `403 agents_only`; a phone's credential counts as unknown). The endpoint is not served on the local-network listener.
- **stdio** (`refab-api mcp`): the launcher reads the token from `REFAB_AGENT_TOKEN` and proxies to the loopback endpoint. It never opens the data folder or the database.
- Every tool call goes through the tool layer under that grant's scopes. `tools/list` lists the whole registry; a tool outside the grant's scopes answers `scope_missing`.
- No OAuth discovery document, no JWKS, no `jsonwebtoken` dependency.

The exact behaviour is in `docs/specs/mcp-tools.md`, "Transports".

### Consequences
- **Good:** no identity provider and no new party; set-up is one token pasted once, shown in the Windows app's Phones & agents page (ADR-0035, W-04).
- **Good:** revoking a grant or the kill switch stops the agent at the next call.
- **Bad:** a client that only supports OAuth discovery for HTTP servers cannot use the HTTP transport; it can use stdio. If that becomes common, option 2 is a later, separate decision.
- **Bad:** a static bearer token on the PC can be read by other programs running as the same user. That is the same trust boundary as the tray's own credential; the token is scoped, revocable and shown only once.
