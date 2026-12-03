# M1-29 · Specs: choosing the Assistant's model provider

**Milestone:** M1 · **Status:** planned · **Depends on:** nothing

## Goal
Write the contract for ADR-0038 before any code: the keys `assistant.provider` (`anthropic` | `openai_compatible` | `none`), `assistant.base_url` and the wider `assistant.model`, their types and their class (safety: person-only); the OpenAI-compatible adapter (Chat Completions with tool calls: how messages, tool calls, tool results, errors and usage map, what is not used); the address rules (https, or http only for loopback and private-network addresses checked on every connection; no credentials in the URL; no redirects); the second secret `openai-compatible-api-key`, optional and bound to its origin; the degraded state `turned_off`; `Check connection` (a person-only route, its test tool and its four outcomes); usage estimated when a provider reports none; the phone's and the Windows app's Settings → Assistant and the chat when the Assistant is off; the Windows app's set-up text for Claude Code, Claude Desktop and other MCP clients; privacy. Specs only; no code.

## Owns (may create and change)
- docs/specs/configuration.md ("Assistant"; the class table rows)
- docs/specs/app-socket.md (provider adapters, degraded states, Check connection, keys, usage)
- docs/specs/safety-policy.md (only: model address rules, keys bound to their origin; rule 6 unchanged)
- docs/specs/app-ui.md and docs/specs/desktop-app.md (Settings → Assistant; the chat when off; Phones & agents set-up text; parity rows)
- docs/privacy.md

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- all code
- docs/decisions/**

## Implements
- [0038-choose-the-assistant-model-provider](../decisions/0038-choose-the-assistant-model-provider.md)
- [configuration](../specs/configuration.md)
- [app-socket](../specs/app-socket.md)
- [safety-policy](../specs/safety-policy.md)

## Decisions it follows
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0022](../decisions/0022-a2ui-for-agent-rendered-cards.md)
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)
- [ADR-0029](../decisions/0029-chat-first-app-with-a-minimal-ui.md)
- [ADR-0035](../decisions/0035-windows-app-is-the-full-control-centre.md)
- [ADR-0037](../decisions/0037-assistant-sets-up-printers-and-keeps-a-logbook.md)
- [ADR-0038](../decisions/0038-choose-the-assistant-model-provider.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] every new key is in the class table as safety
- [ ] the adapter mapping lists each message, tool call, tool result, error and usage field both ways
- [ ] the parity tables name a chat path (a prepared `SettingsCard`) for every new Settings action, and none for entering a key (a secure input)
- [ ] no change weakens rules 4, 5 or 6: a reviewer can find that a key is never sent to an origin other than the one it was entered for
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- README specs list
- (no architecture parts)

## Notes
- Nothing here may let an agent pick the provider, the address or the model: they decide where the person's data goes.
- Name no vendor SDK: the server speaks HTTP itself, as it does to Anthropic today.
